package com.p2premote.app

data class UserMessage(
    val text: String,
    val isError: Boolean
)

/**
 * Pure-Kotlin translations from internal status/error strings into actionable
 * Chinese messages. Kept free of Android APIs so JVM unit tests run directly.
 */
object UserFacingMessages {

    /**
     * Masks a Master Token down to a short suffix fingerprint for confirmation
     * dialogs. Short tokens reveal nothing at all.
     */
    fun tokenFingerprint(token: String): String {
        val clean = token.trim()
        if (clean.isEmpty()) return "（空）"
        if (clean.length <= 4) return "••••"
        return "••••" + clean.takeLast(4)
    }

    fun natTypeLabel(raw: String): String {
        val value = raw.trim()
        if (value.isEmpty()) return "-"
        if (value.any { it.code >= 0x4E00 }) return value
        val lower = value.lowercase()
        return when {
            lower.contains("random") -> "随机对称 NAT（较难直连）"
            lower.contains("linear") || lower.contains("limited") || lower.contains("symmetric") ->
                "线性对称 NAT（较难直连）"
            lower.contains("cone") -> "锥型 NAT（较易直连）"
            lower == "unknown" || lower == "unclassified" -> "探测中"
            else -> "其他 NAT 类型"
        }
    }

    fun connectionStateLabel(raw: String): String {
        return when (raw.trim().lowercase()) {
            "connected" -> "已连接"
            "connecting" -> "连接中"
            "awaiting_peer" -> "等待主机上线"
            "disconnected" -> "未连接"
            "stopped" -> "已停止"
            "error" -> "连接异常"
            else -> "未连接"
        }
    }

    fun describePowerResult(actionLabel: String, result: PowerResult): UserMessage {
        if (!result.accepted) {
            return describePowerRejection(actionLabel, result.error, result.errorCode)
        }
        if (result.dryRun) {
            return UserMessage(
                text = "「$actionLabel」演练完成：电脑端处于演练模式，本次没有真正执行。下一步：请在电脑上打开 P2P Remote 托盘或配置，关闭演练模式后重试。",
                isError = true
            )
        }
        return UserMessage(
            text = "已发送$actionLabel 指令。Windows 约 5 秒后执行，Linux 会在下一分钟执行；设备离线后重新上线通常需要约 1 分钟，请稍候刷新设备状态。",
            isError = false
        )
    }

    fun describePowerRejection(actionLabel: String, rawError: String?, errorCode: Int): UserMessage {
        val lower = rawError.orEmpty().lowercase()
        val text = when {
            lower.contains("disabled by policy") || lower.contains("power control is disabled") ->
                "电脑端已禁用远程电源（策略限制），$actionLabel 指令未发送。下一步：请在电脑上打开 P2P Remote Agent 配置，启用远程电源后重试。"
            lower.contains("confirm_token") ->
                "确认口令为空，$actionLabel 指令未发送。下一步：请重试；若仍失败，请把手机 App 与电脑端 Agent 更新到同一版本。"
            lower.contains("peer_device_id") ->
                "没有指定目标主机，$actionLabel 指令未发送。下一步：请返回设备列表，重新进入该主机后再试。"
            lower.contains("not connected") || (lower.contains("peer") && lower.contains("offline")) ->
                "当前未与目标主机建立直连隧道，$actionLabel 指令未发送。下一步：等待直连恢复，或点击「立即重连」后再试。"
            lower.contains("timeout") || lower.contains("timed out") ->
                "电脑端未在限定时间内响应，$actionLabel 指令可能未执行。下一步：确认主机在线且 Agent 正在运行，然后重试。"
            lower.contains("dry") ->
                "电脑端处于演练模式，$actionLabel 指令不会真正执行。下一步：请在电脑上关闭演练模式后重试。"
            else ->
                "电脑端拒绝了$actionLabel 指令（错误码 $errorCode）。下一步：确认电脑端 Agent 已启用远程电源，或重启 Agent 后重试。"
        }
        return UserMessage(text = text, isError = true)
    }

    /**
     * Converts English `phase_detail` / linking-stage strings into Chinese
     * explanations with a concrete next step. Never returns the raw internal
     * text; unknown technical detail falls back to a short Chinese action hint.
     */
    fun phaseDetailToChinese(raw: String, isPunching: Boolean = true): String {
        val text = raw.trim()
        if (text.isEmpty()) {
            return if (isPunching) "正在探测可直连路径…" else ""
        }
        val lower = text.lowercase()
        return when {
            lower.contains("no usable peer endpoints") ->
                "对方没有可用的直连入口（可能未联网或被路由器拦截）。下一步：确认主机在线，并尝试开启 IPv6 或更换网络。"
            lower.contains("preparing responder candidates") ->
                "正在准备直连候选地址…"
            lower.contains("happy-eyeballs") ->
                "IPv4/IPv6 同时探测均未成功。下一步：检查两端防火墙是否放行 UDP，或更换网络后重试。"
            lower.contains("hole punch failed") || lower.contains("no bidirectional confirmation") ->
                "打洞未成功，双方可能都是对称型 NAT。下一步：尝试启用 IPv6、手机热点或更换网络。"
            lower.contains("handshake") && (lower.contains("timeout") || lower.contains("fail")) ->
                "已找到路径但加密握手超时，可能被防火墙拦截。下一步：检查两端防火墙放行 UDP，然后点击「立即重连」。"
            lower.contains("symmetric") ->
                "检测到对称型 NAT，直连可能受限。下一步：尝试启用 IPv6 或更换网络。"
            lower.contains("probing ipv6") || lower.contains("probing v6") ||
                lower.contains("punching_ipv6") || lower.contains("punching ipv6") ->
                "正在尝试 IPv6 直连…"
            lower.contains("punching_ipv4") || lower.contains("punching ipv4") ||
                lower.contains("udp punch") || lower.contains("probing ipv4") ->
                "正在尝试 IPv4 打洞…"
            lower.contains("discovering") ->
                "正在发现对方地址…"
            lower.contains("peer offline") || lower.contains("offline") ->
                "对方当前离线。下一步：等待主机上线后重试。"
            lower.contains("connected via") ->
                "直连已建立"
            lower.contains("controller") && (lower.contains("unreachable") || lower.contains("disconnect")) ->
                "控制中心连接中断，正在重试…"
            else ->
                if (isPunching) {
                    "正在建立直连，请稍候；若长时间无进展，请点击「立即重连」或更换网络。"
                } else {
                    "直连尚未建立。下一步：点击「立即重连」，并检查两端网络与防火墙。"
                }
        }
    }

    const val CLOUDFLARE_UPLOAD_TOO_LARGE_MESSAGE =
        "应急通道单次上传超限（Cloudflare 免费版上限 100 MB），建议切换直连通道或直连域名上传"

    fun lastErrorToChinese(raw: String?): String? {
        val text = raw?.trim().orEmpty()
        if (text.isEmpty()) return null
        if (text.any { it.code >= 0x4E00 }) return text
        val lower = text.lowercase()
        return when {
            lower.contains("413") ||
                lower.contains("payload too large") ||
                lower.contains("request entity too large") ->
                CLOUDFLARE_UPLOAD_TOO_LARGE_MESSAGE
            lower.contains("401") || lower.contains("unauthorized") ->
                "控制中心 Token 无效或已过期。下一步：重新扫码绑定或手动更新 Token。"
            lower.contains("403") ->
                "控制中心拒绝访问（HTTP 403）。下一步：确认 Token 权限与绑定信息是否正确。"
            lower.contains("failed to connect") || lower.contains("connectexception") ||
                lower.contains("econnrefused") ->
                "无法连接目标服务。下一步：确认控制中心或对端已启动、地址与端口正确，且手机网络可达。"
            lower.contains("connection refused") ->
                "连接被拒绝，控制中心或远端服务可能未启动。下一步：确认服务已启动且地址、端口正确。"
            lower.contains("unexpected end") || lower.contains("connection reset") ||
                lower.contains("broken pipe") ->
                "连接被中断。下一步：检查网络稳定性和防火墙后重试。"
            lower.contains("timeout") || lower.contains("timed out") ->
                "连接超时。下一步：检查网络、防火墙与主机是否在线后重试。"
            lower.contains("dns") || lower.contains("resolve") ->
                "域名解析失败。下一步：检查控制中心地址与手机网络 DNS。"
            lower.contains("no route") || lower.contains("network is unreachable") ->
                "当前网络不可达。下一步：切换 Wi-Fi 或移动数据后重试。"
            lower.contains("no usable peer endpoints") ||
                lower.contains("hole punch") || lower.contains("happy-eyeballs") ||
                lower.contains("symmetric") || lower.contains("handshake") ||
                lower.contains("punching") || lower.contains("probing") ->
                phaseDetailToChinese(text, isPunching = false)
            lower.contains("http ") ->
                "服务返回异常（$text）。下一步：确认控制中心地址、版本与 Token 后重试。"
            else ->
                "连接尚未建立或已中断。下一步：检查网络、防火墙与目标服务后重试。"
        }
    }

    /**
     * Normalizes a failure banner: already-Chinese messages are kept, known
     * English network/internal errors are translated, and unknown values fall
     * back to a short Chinese retry hint.
     */
    fun failureToChinese(raw: String?): String {
        val text = raw?.trim().orEmpty()
        if (text.isEmpty()) return "未知错误，请重试。"
        if (text.any { it.code >= 0x4E00 }) return text
        return lastErrorToChinese(text) ?: "操作失败，请检查网络后重试。"
    }

    fun transferErrorToChinese(
        raw: String?,
        errorCode: Int? = null,
        isDownload: Boolean = false
    ): String {
        val text = raw?.trim().orEmpty()
        val lower = text.lowercase()
        if (text.any { it.code >= 0x4E00 }) {
            return text
        }
        val byRaw = when {
            lower.contains("413") ||
                lower.contains("payload too large") ||
                lower.contains("request entity too large") ->
                CLOUDFLARE_UPLOAD_TOO_LARGE_MESSAGE
            lower.contains("os error 32") ||
                lower.contains("being used by another process") ||
                lower.contains("sharing violation") ->
                "文件正被系统或其他程序占用，无法读取。下一步：关闭占用该文件的程序后重试，系统日志类文件通常无法直接下载。"
            lower.contains("not connected") || lower.contains("peer") ->
                "与目标主机的直连已断开，传输失败。下一步：等待直连恢复后重试。"
            lower.contains("no space") || lower.contains("enospc") ->
                "手机存储空间不足。下一步：清理缓存或存储空间后重试。"
            lower.contains("permission denied") ||
                lower.contains("access is denied") ||
                lower.contains("access denied") ||
                lower.contains("os error 5") ||
                lower.contains("permission") ->
                "没有访问权限。下一步：检查远端目录权限或手机文件访问权限后重试。"
            lower.contains("no such file") || lower.contains("not found") ->
                "文件或目录不存在。下一步：刷新文件列表后重试。"
            lower.contains("timeout") || lower.contains("timed out") ->
                "传输超时。下一步：检查两端网络后重试。"
            lower.contains("protocol") ||
                lower.contains("content-length") ||
                lower.contains("fixed-length") ||
                lower.contains("exceeded") ||
                lower.contains("unexpected end") ->
                "文件流长度异常或读取中断。下一步：重新选择文件后重试。"
            lower.contains("cannot read") || (lower.contains("read") && lower.contains("file")) ->
                "无法读取所选文件。下一步：确认文件仍可访问后重新选择。"
            else -> null
        }
        if (byRaw != null) return byRaw
        val byCode = when (errorCode) {
            P2pNative.ERR_INVALID_CONFIG -> "配置无效，无法启动传输。下一步：重新绑定控制中心或重启直连隧道后再试。"
            P2pNative.ERR_NOT_STARTED -> "直连隧道未启动或已断开，传输未开始。下一步：返回设备页确认直连已恢复后重试。"
            P2pNative.ERR_CONNECT_FAILED -> "无法连接远端设备。下一步：等待直连恢复后重试。"
            P2pNative.ERR_RPC -> "远端拒绝或未响应文件请求。下一步：确认对方 Agent 正在运行且文件共享已开启。"
            P2pNative.ERR_INVALID_ARGUMENT -> "文件路径或参数无效。下一步：确认远端路径存在且不含非法字符。"
            else -> null
        }
        if (byCode != null) return byCode
        val base = if (isDownload) {
            "传输失败。下一步：确认直连正常、远端文件可读后重试。"
        } else {
            "传输失败。下一步：确认直连正常、远端路径可写后重试。"
        }
        val brief = text.replace('\r', ' ').replace('\n', ' ').trim().take(90)
        return if (brief.isNotEmpty()) "$base（$brief）" else base
    }

    /**
     * Produces a short, jargon-free explanation of why direct P2P is blocked
     * while the host is online on the controller.
     */
    fun plainDirectBlockedReason(
        phaseDetail: String?,
        natType: String?,
        isThirdPartyVpnActive: Boolean,
        isPunching: Boolean
    ): String {
        if (isThirdPartyVpnActive) {
            return "手机正开启其他 VPN / 代理软件，可能会挡住直连通道"
        }
        val detail = phaseDetail.orEmpty().lowercase()
        val nat = natType.orEmpty().lowercase()
        return when {
            detail.contains("对称") || detail.contains("symmetric") ||
                nat.contains("symmetric") || nat.contains("random") || nat.contains("linear") ->
                "当前路由器或运营商网络限制较严（常见于公司/校园网或部分 4G/5G），暂时无法直接打通"
            detail.contains("防火墙") || detail.contains("firewall") || detail.contains("handshake") ->
                "电脑防火墙或安全软件可能拦截了直连数据包"
            detail.contains("没有可用") || detail.contains("no usable") ->
                "暂未获取到电脑可直连的网络地址，可能刚切换网络或被路由器拦截"
            isPunching ->
                "正在自动尝试不同线路打通直连，若等待超过 10 秒可手动重连或切应急通道"
            else ->
                "当前网络环境暂时未能建立直连，可先点「立即重连」或切到应急通道传文件"
        }
    }
}
