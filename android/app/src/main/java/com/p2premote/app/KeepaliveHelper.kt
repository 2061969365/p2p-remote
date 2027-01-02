package com.p2premote.app

import android.Manifest
import android.annotation.SuppressLint
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.PowerManager
import android.provider.Settings
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import java.util.Locale

data class OemBackgroundInfo(
    val brandKey: String,
    val displayName: String,
    val shortTip: String,
    val guideSteps: String
)

data class KeepaliveNotificationContent(
    val title: String,
    val text: String
)

data class KeepaliveState(
    val batteryOptimizationIgnored: Boolean,
    val notificationsEnabled: Boolean,
    val notificationPermissionRequired: Boolean,
    val lowLatencyWifiLockSupported: Boolean,
    val oemInfo: OemBackgroundInfo,
    val oemBackgroundConfirmed: Boolean = false,
    val batteryWhitelistConfirmed: Boolean = false
) {
    /** True when the OS reports battery exemption or the user manually confirmed it. */
    val effectiveBatteryReady: Boolean
        get() = batteryOptimizationIgnored || batteryWhitelistConfirmed

    /** Items the OS can actually verify for us (battery whitelist + notifications). */
    val systemVerified: Boolean
        get() = effectiveBatteryReady && notificationsEnabled

    /** Fully configured only after the user also confirms OEM self-start/background limits. */
    val isFullyConfigured: Boolean
        get() = systemVerified && oemBackgroundConfirmed
}

enum class KeepaliveReadiness {
    /** Battery whitelist or notifications are still missing (system-verifiable). */
    SYSTEM_NOT_READY,
    /** System items are green, but OEM self-start/background limits are unconfirmed. */
    OEM_UNCONFIRMED,
    /** System items verified and the user explicitly confirmed OEM settings. */
    READY
}

/**
 * Pure-Kotlin keepalive decision logic so fast JVM unit tests run without Robolectric.
 */
object KeepaliveAdvisor {

    const val DEFAULT_RECONNECT_COOLDOWN_MS = 15_000L
    const val WATCHDOG_ACTIVE_INTERVAL_MS = 2_500L
    const val WATCHDOG_IDLE_INTERVAL_MS = 15_000L

    fun shouldHoldHighPerfLocks(
        isScreenInteractive: Boolean,
        activeTransferCount: Int,
        hasActiveVpn: Boolean,
        hasActiveTunnelTraffic: Boolean,
        isConnectingOrPunching: Boolean = false
    ): Boolean {
        return isScreenInteractive ||
            activeTransferCount > 0 ||
            hasActiveVpn ||
            hasActiveTunnelTraffic ||
            isConnectingOrPunching
    }

    fun computeWatchdogIntervalMs(
        isScreenInteractive: Boolean,
        activeTransferCount: Int,
        isConnectingOrPunching: Boolean
    ): Long {
        return if (isScreenInteractive || activeTransferCount > 0 || isConnectingOrPunching) {
            WATCHDOG_ACTIVE_INTERVAL_MS
        } else {
            WATCHDOG_IDLE_INTERVAL_MS
        }
    }

    fun evaluateReadiness(state: KeepaliveState): KeepaliveReadiness {
        return when {
            !state.systemVerified -> KeepaliveReadiness.SYSTEM_NOT_READY
            !state.oemBackgroundConfirmed -> KeepaliveReadiness.OEM_UNCONFIRMED
            else -> KeepaliveReadiness.READY
        }
    }

    fun detectOem(manufacturer: String, brand: String = ""): OemBackgroundInfo {
        val combined = "${manufacturer.trim()} ${brand.trim()}".lowercase(Locale.US)
        return when {
            combined.contains("xiaomi") || combined.contains("redmi") || combined.contains("poco") -> {
                OemBackgroundInfo(
                    brandKey = "xiaomi",
                    displayName = "小米 / HyperOS / MIUI",
                    shortTip = "建议开启「自启动」并设为「无限制」省电策略",
                    guideSteps = "应用详情 → 省电策略 → 选择「无限制」；同时开启「自启动」，并在多任务界面锁定本应用。"
                )
            }
            combined.contains("oppo") || combined.contains("oneplus") || combined.contains("realme") -> {
                OemBackgroundInfo(
                    brandKey = "oppo",
                    displayName = "OPPO / 一加 / ColorOS",
                    shortTip = "建议允许「完全后台行为」与「自启动」",
                    guideSteps = "应用详情 → 耗电管理 → 开启「允许完全后台行为」及「允许自启动」，并在最近任务界面上锁。"
                )
            }
            combined.contains("vivo") || combined.contains("iqoo") -> {
                OemBackgroundInfo(
                    brandKey = "vivo",
                    displayName = "vivo / iQOO / OriginOS",
                    shortTip = "建议允许「后台高耗电」与「自启动」",
                    guideSteps = "应用详情 → 电池 → 后台耗电管理 → 选择「允许后台高耗电」，并开启「自启动」。"
                )
            }
            combined.contains("huawei") || combined.contains("honor") -> {
                OemBackgroundInfo(
                    brandKey = "huawei",
                    displayName = "华为 / 荣耀 / HarmonyOS",
                    shortTip = "建议在「应用启动管理」中改为手动并全开",
                    guideSteps = "应用启动管理 → 关闭「自动管理」，同时开启「允许自启动」「允许关联启动」「允许后台活动」。"
                )
            }
            combined.contains("samsung") -> {
                OemBackgroundInfo(
                    brandKey = "samsung",
                    displayName = "三星 / One UI",
                    shortTip = "建议将电池设为「不受限制」并移出深度休眠",
                    guideSteps = "应用详情 → 电池 → 选择「不受限制」；确保本应用不在「休眠/深度休眠应用」列表中。"
                )
            }
            else -> {
                OemBackgroundInfo(
                    brandKey = "generic",
                    displayName = "原生安卓 / 其他机型",
                    shortTip = "建议将电池优化设为「不受限制」以防后台断连",
                    guideSteps = "应用详情 → 电池 → 选择「不受限制 / 不优化」，确保切到 Moonlight 时隧道不被系统暂停。"
                )
            }
        }
    }

    fun formatNotificationText(
        status: P2pStatus,
        engineActive: Boolean,
        isReconnecting: Boolean = false
    ): KeepaliveNotificationContent {
        val title = "P2P Remote · 零中继保活"
        if (!engineActive) {
            return KeepaliveNotificationContent(
                title = title,
                text = "直连隧道已停止"
            )
        }

        val connectedLinks = status.links.filter { it.isConnected }
        if (connectedLinks.isNotEmpty()) {
            val count = connectedLinks.size
            val primary = connectedLinks.first()
            val rtt = primary.rttMs?.takeIf { it > 0.0 && it.isFinite() }
                ?: status.stats?.rttMs?.takeIf { it > 0.0 && it.isFinite() }
            val rttText = rtt?.let { String.format(Locale.US, " · %.0f ms", it) } ?: ""
            val pathTag = when (primary.pathKind.lowercase(Locale.US)) {
                "direct_lan" -> " · 局域网"
                "direct_ipv6" -> " · IPv6"
                "punch_ipv4" -> " · IPv4 打洞"
                "direct_ipv4" -> " · IPv4"
                else -> ""
            }
            val detail = if (rttText.isNotEmpty()) rttText else pathTag
            return KeepaliveNotificationContent(
                title = title,
                text = "已直连 $count 台主机$detail（零中继）"
            )
        }

        if (isReconnecting) {
            return KeepaliveNotificationContent(
                title = title,
                text = "正在后台重连…"
            )
        }

        val punchingLink = status.links.firstOrNull { it.isPunching }
        if (punchingLink != null) {
            val phase = when {
                punchingLink.state.equals("punching_ipv6", ignoreCase = true) ||
                    punchingLink.pathKind.contains("ipv6", ignoreCase = true) -> "正在后台 IPv6 探测…"
                punchingLink.state.equals("punching_ipv4", ignoreCase = true) ||
                    punchingLink.pathKind.contains("ipv4", ignoreCase = true) -> "正在后台 IPv4 打洞…"
                else -> "正在后台打洞直连…"
            }
            return KeepaliveNotificationContent(
                title = title,
                text = phase
            )
        }

        if (status.state.equals("error", ignoreCase = true) && !status.lastError.isNullOrBlank()) {
            val friendly = UserFacingMessages.lastErrorToChinese(status.lastError)
                ?: "直连尚未建立，请回到 App 重试或更换网络"
            val concise = friendly.replace('\n', ' ').trim().take(48)
            return KeepaliveNotificationContent(
                title = title,
                text = "连接异常：$concise"
            )
        }

        if (status.controllerConnected) {
            return KeepaliveNotificationContent(
                title = title,
                text = "信令在线 · 等待主机上线"
            )
        }

        return KeepaliveNotificationContent(
            title = title,
            text = "正在建立零中继直连隧道…"
        )
    }

    /**
     * Returns true ONLY when the service should gently invoke `nativeReconnect`
     * to recover a disconnected controller/tunnel without disrupting a healthy peer
     * or causing a reconnect storm when 0 target peers are online.
     */
    fun shouldAutoReconnect(
        status: P2pStatus,
        engineActive: Boolean,
        explicitlyStopped: Boolean,
        lastReconnectMs: Long,
        nowMs: Long,
        cooldownMs: Long = DEFAULT_RECONNECT_COOLDOWN_MS,
        hasOnlineTargetPeer: Boolean = status.links.any {
            !it.state.equals("offline", ignoreCase = true) &&
                !it.phaseDetail.contains("offline", ignoreCase = true)
        }
    ): Boolean {
        if (explicitlyStopped || !engineActive) return false
        if (nowMs - lastReconnectMs < cooldownMs) return false
        val hasConnectedPeer = status.links.any { it.isConnected } || status.connectedPeers.isNotEmpty()
        val hasPunchingPeer = status.links.any { it.isPunching }
        if (hasConnectedPeer) return false
        if (hasPunchingPeer && status.controllerConnected) return false
        return !status.controllerConnected ||
            status.state.equals("error", ignoreCase = true) ||
            (hasOnlineTargetPeer && !hasConnectedPeer && !hasPunchingPeer)
    }

    /**
     * Determines whether a `NetworkCallback` event represents a real underlying network
     * change worth triggering a debounced reconnect for.
     */
    fun isMeaningfulNetworkChange(
        previousSig: String?,
        nextSig: String,
        prevIsVpnOnly: Boolean,
        nextIsVpnOnly: Boolean
    ): Boolean {
        if (previousSig.isNullOrBlank()) return false
        if (nextSig.isBlank() || nextSig.endsWith(":unknown")) return false
        if (previousSig == nextSig) return false
        if (nextIsVpnOnly || prevIsVpnOnly) {
            val prevHandle = previousSig.substringBefore(':')
            val nextHandle = nextSig.substringBefore(':')
            if (prevHandle == nextHandle) return false
            // Pure VPN-only overlay appearance/disappearance without a new physical handle.
            if (nextIsVpnOnly) return false
        }
        return true
    }

    /**
     * Whether a `START_STICKY` null-intent restart or watchdog tick should restore the engine.
     */
    fun shouldRestorePersistedEngine(
        explicitlyStopped: Boolean,
        persistedConfigJson: String?
    ): Boolean {
        return !explicitlyStopped && !persistedConfigJson.isNullOrBlank()
    }

    /**
     * Builds a stable fingerprint from routable IPv4/IPv6 link addresses.
     *
     * Unspecified (`::`), loopback (`::1`, `127.0.0.0/8`), multicast (`ff00::/8`),
     * link-local (`fe80::/10`, `169.254.0.0/16`), ULA (`fc00::/7`), and IPv4-mapped
     * (`::ffff:0:0/96`) addresses are ignored. IPv4 addresses are kept verbatim;
     * IPv6 addresses are collapsed to their canonical `/64` network prefix so
     * SLAAC/RFC 4941 temporary privacy address churn within the same subnet does
     * not churn the fingerprint. Remaining entries are deduplicated and sorted,
     * with family prefixes (`v4:`/`v6:`) making family loss/appearance explicit.
     */
    fun linkAddressSignature(addresses: List<String>?): String {
        if (addresses.isNullOrEmpty()) return ""
        return addresses.asSequence()
            .mapNotNull { normalizeLinkAddress(it) }
            .distinct()
            .sorted()
            .joinToString(",")
    }

    /**
     * Whether [nextSig] is a real address-family/IP change relative to [previousSig].
     * The first observation (`previousSig == null`) only establishes the baseline.
     */
    fun isMeaningfulAddressChange(previousSig: String?, nextSig: String): Boolean {
        if (previousSig.isNullOrBlank()) return false
        if (nextSig.isBlank()) return false
        return previousSig != nextSig
    }

    /**
     * When link addresses churn on the SAME physical network (e.g. 5G carrier IPv6/IPv4
     * renumbering) while a non-LAN peer tunnel is active, prefer a non-destructive soft
     * path probe before escalating to a full network-change teardown.
     */
    fun shouldSoftProbeOnAddressChange(
        samePhysicalNetwork: Boolean,
        hasActiveNonLanPeer: Boolean
    ): Boolean = samePhysicalNetwork && hasActiveNonLanPeer

    private fun normalizeLinkAddress(raw: String): String? {
        val trimmed = raw.trim().trim('[', ']')
        if (trimmed.isEmpty()) return null
        val withoutZone = trimmed.substringBefore('%').trim()
        if (withoutZone.isEmpty()) return null
        return if (withoutZone.contains(':')) {
            normalizeIpv6(withoutZone)?.let { "v6:$it" }
        } else {
            normalizeIpv4(withoutZone)?.let { "v4:$it" }
        }
    }

    private fun parseIpv4Octets(raw: String): IntArray? {
        val parts = raw.split('.')
        if (parts.size != 4) return null
        val octets = IntArray(4)
        for (index in parts.indices) {
            val part = parts[index]
            if (part.isEmpty() || part.length > 3) return null
            if (part.any { it !in '0'..'9' }) return null
            val value = part.toIntOrNull() ?: return null
            if (value !in 0..255) return null
            octets[index] = value
        }
        return octets
    }

    private fun normalizeIpv4(raw: String): String? {
        val octets = parseIpv4Octets(raw) ?: return null
        val isLoopback = octets[0] == 127
        val isLinkLocal = octets[0] == 169 && octets[1] == 254
        if (isLoopback || isLinkLocal) return null
        return octets.joinToString(".")
    }

    private fun normalizeIpv6(raw: String): String? {
        var text = raw.lowercase(Locale.US)
        if (text.contains('.')) {
            val lastColon = text.lastIndexOf(':')
            if (lastColon < 0) return null
            val v4 = parseIpv4Octets(text.substring(lastColon + 1)) ?: return null
            val hi = ((v4[0] shl 8) or v4[1]).toString(16)
            val lo = ((v4[2] shl 8) or v4[3]).toString(16)
            text = text.substring(0, lastColon + 1) + "$hi:$lo"
        }
        if (text.count { it == ':' } < 2) return null
        val doubleColonParts = text.split("::")
        if (doubleColonParts.size > 2) return null
        val head = if (doubleColonParts[0].isEmpty()) {
            emptyList()
        } else {
            doubleColonParts[0].split(':')
        }
        val tail = if (doubleColonParts.size == 2 && doubleColonParts[1].isNotEmpty()) {
            doubleColonParts[1].split(':')
        } else {
            emptyList()
        }
        val explicitGroups = head + tail
        val invalidGroup = explicitGroups.any { group ->
            group.isEmpty() || group.length > 4 ||
                group.any { c -> c !in '0'..'9' && c !in 'a'..'f' }
        }
        if (invalidGroup) return null
        if (doubleColonParts.size == 2) {
            if (explicitGroups.size > 7) return null
        } else if (explicitGroups.size != 8) {
            return null
        }
        val groups = IntArray(8)
        var index = 0
        for (group in head) {
            groups[index++] = group.toInt(16)
        }
        index += 8 - explicitGroups.size
        for (group in tail) {
            if (index >= 8) return null
            groups[index++] = group.toInt(16)
        }
        if (index != 8) return null
        val isUnspecified = (0..7).all { groups[it] == 0 }
        val isLoopback = (0..6).all { groups[it] == 0 } && groups[7] == 1
        val isMulticast = (groups[0] and 0xff00) == 0xff00
        val isLinkLocal = (groups[0] and 0xffc0) == 0xfe80
        val isUla = (groups[0] and 0xfe00) == 0xfc00
        val isIpv4Mapped = (0..4).all { groups[it] == 0 } && groups[5] == 0xffff
        if (isUnspecified || isLoopback || isMulticast || isLinkLocal || isUla || isIpv4Mapped) {
            return null
        }
        return "${groups[0].toString(16)}:${groups[1].toString(16)}:${groups[2].toString(16)}:${groups[3].toString(16)}::/64"
    }
}

object KeepaliveHelper {

    fun isIgnoringBatteryOptimizations(context: Context): Boolean {
        val pm = context.getSystemService(Context.POWER_SERVICE) as? PowerManager ?: return false
        return runCatching { pm.isIgnoringBatteryOptimizations(context.packageName) }.getOrDefault(false)
    }

    fun isNotificationPermissionRequired(): Boolean {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU
    }

    fun hasNotificationPermission(context: Context): Boolean {
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            ContextCompat.checkSelfPermission(
                context,
                Manifest.permission.POST_NOTIFICATIONS
            ) == PackageManager.PERMISSION_GRANTED
        } else {
            true
        }
    }

    fun areNotificationsEnabled(context: Context): Boolean {
        if (!hasNotificationPermission(context)) return false
        return runCatching {
            NotificationManagerCompat.from(context).areNotificationsEnabled()
        }.getOrDefault(true)
    }

    fun readState(context: Context): KeepaliveState {
        return KeepaliveState(
            batteryOptimizationIgnored = isIgnoringBatteryOptimizations(context),
            notificationsEnabled = areNotificationsEnabled(context),
            notificationPermissionRequired = isNotificationPermissionRequired(),
            lowLatencyWifiLockSupported = Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q,
            oemInfo = KeepaliveAdvisor.detectOem(Build.MANUFACTURER.orEmpty(), Build.BRAND.orEmpty()),
            oemBackgroundConfirmed = isOemBackgroundConfirmed(context),
            batteryWhitelistConfirmed = isBatteryWhitelistConfirmed(context)
        )
    }

    /**
     * OEM self-start / background-limit settings cannot be read reliably on
     * Android. We only record the user's explicit confirmation instead of
     * pretending the system verified them.
     */
    fun isOemBackgroundConfirmed(context: Context): Boolean {
        val prefs = context.applicationContext
            .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        return prefs.getBoolean(KEY_OEM_BACKGROUND_CONFIRMED, false)
    }

    fun setOemBackgroundConfirmed(context: Context, confirmed: Boolean) {
        val prefs = context.applicationContext
            .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        prefs.edit().putBoolean(KEY_OEM_BACKGROUND_CONFIRMED, confirmed).apply()
    }

    fun isBatteryWhitelistConfirmed(context: Context): Boolean {
        val prefs = context.applicationContext
            .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        return prefs.getBoolean(KEY_BATTERY_WHITELIST_CONFIRMED, false)
    }

    fun setBatteryWhitelistConfirmed(context: Context, confirmed: Boolean) {
        val prefs = context.applicationContext
            .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        prefs.edit().putBoolean(KEY_BATTERY_WHITELIST_CONFIRMED, confirmed).apply()
    }

    private const val PREFS_NAME = "p2p_remote_keepalive"
    private const val KEY_OEM_BACKGROUND_CONFIRMED = "oem_background_confirmed"
    private const val KEY_BATTERY_WHITELIST_CONFIRMED = "battery_whitelist_confirmed"

    @SuppressLint("BatteryLife")
    fun requestIgnoreBatteryOptimizations(context: Context) {
        if (isIgnoringBatteryOptimizations(context)) {
            openBatteryOptimizationListOrDetails(context)
            return
        }
        val directIntent = Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS).apply {
            data = Uri.parse("package:${context.packageName}")
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        if (tryStartActivity(context, directIntent)) return
        openBatteryOptimizationListOrDetails(context)
    }

    private fun openBatteryOptimizationListOrDetails(context: Context) {
        val listIntent = Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS).apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        if (tryStartActivity(context, listIntent)) return
        openAppDetailsSettings(context)
    }

    fun openNotificationSettings(context: Context) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val intent = Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).apply {
                putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName)
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            if (tryStartActivity(context, intent)) return
        }
        openAppDetailsSettings(context)
    }

    fun openOemBackgroundSettings(context: Context) {
        val oem = KeepaliveAdvisor.detectOem(Build.MANUFACTURER.orEmpty(), Build.BRAND.orEmpty())
        val candidates = when (oem.brandKey) {
            "xiaomi" -> listOf(
                ComponentName("com.miui.securitycenter", "com.miui.permcenter.autostart.AutoStartManagementActivity"),
                ComponentName("com.miui.powerkeeper", "com.miui.powerkeeper.ui.HiddenAppsConfigActivity")
            )
            "oppo" -> listOf(
                ComponentName("com.coloros.safecenter", "com.coloros.safecenter.permission.startup.StartupAppListActivity"),
                ComponentName("com.oplus.battery", "com.oplus.powermanager.fuelgaue.PowerUsageModelActivity"),
                ComponentName("com.coloros.oppoguardelf", "com.coloros.powermanager.fuelgaue.PowerUsageModelActivity")
            )
            "vivo" -> listOf(
                ComponentName("com.iqoo.secure", "com.iqoo.secure.ui.phoneoptimize.AddWhiteListActivity"),
                ComponentName("com.vivo.permissionmanager", "com.vivo.permissionmanager.activity.BgStartUpManagerActivity"),
                ComponentName("com.iqoo.powersaving", "com.iqoo.powersaving.PowerSavingManagerActivity")
            )
            "huawei" -> listOf(
                ComponentName("com.huawei.systemmanager", "com.huawei.systemmanager.startupmgr.ui.StartupNormalAppListActivity"),
                ComponentName("com.huawei.systemmanager", "com.huawei.systemmanager.appcontrol.activity.StartupAppControlActivity"),
                ComponentName("com.huawei.systemmanager", "com.huawei.systemmanager.optimize.process.ProtectActivity")
            )
            "samsung" -> listOf(
                ComponentName("com.samsung.android.lool", "com.samsung.android.sm.ui.battery.BatteryActivity"),
                ComponentName("com.samsung.android.sm", "com.samsung.android.sm.ui.battery.BatteryActivity")
            )
            else -> emptyList()
        }

        for (component in candidates) {
            val intent = Intent().apply {
                this.component = component
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            if (tryStartActivity(context, intent)) return
        }

        openBatteryOptimizationListOrDetails(context)
    }

    fun openAppDetailsSettings(context: Context) {
        val intent = Intent(
            Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
            Uri.parse("package:${context.packageName}")
        ).apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        tryStartActivity(context, intent)
    }

    private fun tryStartActivity(context: Context, intent: Intent): Boolean {
        // Do not gate on intent.resolveActivity(pm): on Android 11+ package visibility
        // hides OEM settings packages from queries even when startActivity() succeeds.
        return runCatching {
            context.startActivity(intent)
            true
        }.getOrDefault(false)
    }
}
