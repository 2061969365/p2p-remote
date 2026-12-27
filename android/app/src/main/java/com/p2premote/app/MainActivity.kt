package com.p2premote.app

import android.app.Activity
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.net.VpnService
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.provider.MediaStore
import android.provider.OpenableColumns
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.outlined.Devices
import androidx.compose.material.icons.outlined.Person
import androidx.compose.material.icons.outlined.SwapVert
import androidx.compose.material.icons.rounded.ArrowDownward
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.ChevronRight
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Computer
import androidx.compose.material.icons.rounded.ContentCopy
import androidx.compose.material.icons.rounded.ContentPaste
import androidx.compose.material.icons.rounded.CreateNewFolder
import androidx.compose.material.icons.rounded.DeleteOutline
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.DesktopWindows
import androidx.compose.material.icons.rounded.Devices
import androidx.compose.material.icons.rounded.Download
import androidx.compose.material.icons.rounded.Edit
import androidx.compose.material.icons.rounded.ExpandLess
import androidx.compose.material.icons.rounded.ExpandMore
import androidx.compose.material.icons.rounded.Folder
import androidx.compose.material.icons.rounded.FolderOpen
import androidx.compose.material.icons.rounded.Image
import androidx.compose.material.icons.rounded.InsertDriveFile
import androidx.compose.material.icons.rounded.Lan
import androidx.compose.material.icons.rounded.LaptopMac
import androidx.compose.material.icons.rounded.Link
import androidx.compose.material.icons.rounded.LinkOff
import androidx.compose.material.icons.rounded.Person
import androidx.compose.material.icons.rounded.PhotoLibrary
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.PowerSettingsNew
import androidx.compose.material.icons.rounded.QrCodeScanner
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.RestartAlt
import androidx.compose.material.icons.rounded.Shield
import androidx.compose.material.icons.rounded.Speed
import androidx.compose.material.icons.rounded.Storage
import androidx.compose.material.icons.rounded.SubdirectoryArrowLeft
import androidx.compose.material.icons.rounded.SwapVert
import androidx.compose.material.icons.rounded.Terminal
import androidx.compose.material.icons.rounded.UploadFile
import androidx.compose.material.icons.rounded.VerifiedUser
import androidx.compose.material.icons.rounded.VpnKey
import androidx.compose.material.icons.rounded.WarningAmber
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationBarItemDefaults
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import java.io.File
import java.util.Locale
import java.util.UUID

// D1 · 晴空工坊 · Cloud Precision Palette
private val D1Canvas = Color(0xFFF5F6F8)
private val D1Card = Color(0xFFFFFFFF)
private val D1Border = Color(0xFFE6E9EF)
private val D1InkPrimary = Color(0xFF111318)
private val D1InkSecondary = Color(0xFF5A6270)
private val D1InkMuted = Color(0xFF8A93A2)
private val D1Cobalt = Color(0xFF2563EB)
private val D1CobaltSoft = Color(0xFFEFF6FF)
private val D1Green = Color(0xFF16A34A)
private val D1GreenSoft = Color(0xFFF0FDF4)
private val D1Amber = Color(0xFFD97706)
private val D1AmberSoft = Color(0xFFFFFBEB)
private val D1Danger = Color(0xFFDC2626)
private val D1DangerSoft = Color(0xFFFEF2F2)

private val D1ColorScheme = lightColorScheme(
    primary = D1Cobalt,
    onPrimary = Color.White,
    primaryContainer = D1CobaltSoft,
    onPrimaryContainer = D1Cobalt,
    secondary = D1Green,
    onSecondary = Color.White,
    secondaryContainer = D1GreenSoft,
    onSecondaryContainer = D1Green,
    background = D1Canvas,
    onBackground = D1InkPrimary,
    surface = D1Card,
    onSurface = D1InkPrimary,
    surfaceVariant = Color(0xFFECEFF4),
    onSurfaceVariant = D1InkSecondary,
    outline = D1Border,
    error = D1Danger,
    onError = Color.White
)

private val TnumStyle = TextStyle(fontFeatureSettings = "tnum")

private data class QuickPath(
    val label: String,
    val subtitle: String,
    val path: String,
    val icon: ImageVector
)

private data class TransferRecord(
    val id: String,
    val hostId: String,
    val hostName: String,
    val fileName: String,
    val direction: String, // "up" | "down"
    val status: String,    // "传输中" | "已完成" | "失败"
    val detail: String,
    val progressPct: Int? = null,
    val speedText: String = ""
)

class MainActivity : ComponentActivity() {

    private val pendingDeepLinkBind = MutableStateFlow<BindPayload?>(null)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        handleIncomingIntent(intent)
        setContent {
            MaterialTheme(colorScheme = D1ColorScheme) {
                P2pRemoteApp(
                    pendingDeepLinkBind = pendingDeepLinkBind,
                    onConsumeDeepLinkBind = { pendingDeepLinkBind.value = null }
                )
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleIncomingIntent(intent)
    }

    private fun handleIncomingIntent(intent: Intent?) {
        val data = intent?.dataString ?: return
        val parsed = BindUriParser.parse(data) ?: return
        pendingDeepLinkBind.value = parsed
    }
}

@Composable
private fun P2pRemoteApp(
    pendingDeepLinkBind: MutableStateFlow<BindPayload?>,
    onConsumeDeepLinkBind: () -> Unit
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val bindStore = remember { BindStore(context) }
    val status by P2pForegroundService.statusFlow.collectAsState()
    val deepLinkBind by pendingDeepLinkBind.collectAsState()

    var selectedTab by remember { mutableIntStateOf(0) }
    var showQrScanner by remember { mutableStateOf(false) }
    var showManualBindDialog by remember { mutableStateOf(false) }
    var showHostDetailId by remember { mutableStateOf<String?>(null) }
    var moonlightGuideHost by remember { mutableStateOf<DeviceItem?>(null) }

    var controllerUrl by remember { mutableStateOf(bindStore.controllerUrl) }
    var masterToken by remember { mutableStateOf(bindStore.masterToken) }
    var activeHostId by remember { mutableStateOf(bindStore.activeHostId) }
    var transferHostId by remember { mutableStateOf(bindStore.activeHostId) }
    var peerAddr by remember { mutableStateOf(bindStore.peerAddr) }
    var pskB64 by remember { mutableStateOf(bindStore.pskB64) }
    var enableFec by remember { mutableStateOf(bindStore.enableFec) }
    var enableVpnMode by remember { mutableStateOf(bindStore.enableVpnMode) }

    var devices by remember { mutableStateOf<List<DeviceItem>>(emptyList()) }
    var links by remember { mutableStateOf<List<LinkItem>>(emptyList()) }
    var networkConfig by remember { mutableStateOf(NetworkConfig()) }
    var isBoundVerified by remember { mutableStateOf(false) }
    var isSyncing by remember { mutableStateOf(false) }
    var bannerMessage by remember { mutableStateOf<Pair<String, Boolean>?>(null) } // message to isError
    var transfers by remember { mutableStateOf<List<TransferRecord>>(emptyList()) }
    var sunshineReachable by remember { mutableStateOf<Boolean?>(null) }
    var isProbingSunshine by remember { mutableStateOf(false) }
    var autoStartKey by remember { mutableStateOf<String?>(null) }
    var qrBindError by remember { mutableStateOf<String?>(null) }
    var qrVerifyAttemptSeq by remember { mutableIntStateOf(0) }
    var isVerifyingQr by remember { mutableStateOf(false) }
    val networkWriteMutex = remember { Mutex() }

    val selfDeviceId = remember { bindStore.deviceId }
    val clipboard = LocalClipboardManager.current

    val hostDevices = remember(devices, selfDeviceId) {
        devices.filterNot { it.deviceId == selfDeviceId && it.os.equals("android", ignoreCase = true) }
    }

    val activeSunshineTargetId = remember(networkConfig, selfDeviceId) {
        BindUriParser.activeSunshineTarget(networkConfig, selfDeviceId)
    }

    val vpnPrepareLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.StartActivityForResult()
    ) { result ->
        if (result.resultCode == Activity.RESULT_OK) {
            enableVpnMode = true
            bindStore.enableVpnMode = true
            context.startService(
                Intent(context, P2pVpnService::class.java).apply {
                    action = P2pVpnService.ACTION_START_VPN
                    putExtra(P2pVpnService.EXTRA_ENABLE_FEC, enableFec)
                }
            )
            bannerMessage = "已开启可选虚拟网卡 VPN 模式" to false
        } else {
            enableVpnMode = false
            bindStore.enableVpnMode = false
            bannerMessage = "未授予 VPN 权限，保持默认免 VPN 模式" to true
        }
    }

    val mutateAndSaveNetwork: suspend (
        controllerUrlOverride: String?,
        tokenOverride: String?,
        transform: (NetworkConfig) -> NetworkConfig
    ) -> Result<Pair<NetworkConfig, Int>> = { urlOpt, tokOpt, transform ->
        val url = (urlOpt ?: controllerUrl).trim()
        val tok = (tokOpt ?: masterToken).trim()
        if (url.isBlank() || tok.isBlank()) {
            Result.failure(IllegalStateException("尚未绑定控制中心"))
        } else {
            networkWriteMutex.withLock {
                val freshRes = ControllerClient.fetchNetwork(url, tok)
                val freshConfig = freshRes.getOrElse { return@withLock Result.failure(it) }.config
                val nextConfig = transform(freshConfig).copy(allowRelay = false)
                val saveRes = ControllerClient.saveNetwork(
                    controllerUrl = url,
                    token = tok,
                    rawJson = nextConfig.toJson()
                )
                saveRes.map { pushed ->
                    networkConfig = nextConfig
                    nextConfig to pushed
                }
            }
        }
    }

    val probeSunshine: () -> Unit = {
        scope.launch {
            isProbingSunshine = true
            val reachable = ControllerClient.probeLocalSunshine().getOrDefault(false)
            sunshineReachable = reachable
            isProbingSunshine = false
        }
    }

    val startTunnel: (String?, String?, Boolean?) -> Unit = { targetPeerOverride, targetDeviceOverride, fecOverride ->
        val url = controllerUrl.trim()
        val tok = masterToken.trim()
        val isControllerMode = url.isNotBlank() && tok.isNotBlank()
        val resolvedDevice = targetDeviceOverride?.takeIf { it.isNotBlank() } ?: activeHostId
        // In controller-managed mode, pass empty peerAddr and pskB64 so native
        // from_config_json enters controller-managed mode cleanly.
        val resolvedPeer = if (isControllerMode) {
            ""
        } else {
            targetPeerOverride?.takeIf { it.isNotBlank() } ?: peerAddr.trim()
        }
        val resolvedPsk = if (isControllerMode) "" else pskB64.trim()
        val useFec = fecOverride ?: enableFec
        val cfg = P2pConfig(
            pskB64 = resolvedPsk,
            peerAddr = resolvedPeer,
            signalingUrl = url,
            deviceId = selfDeviceId,
            peerDeviceId = resolvedDevice,
            masterToken = tok,
            forwards = P2pPresets.sunshineMoonlight().map { it.toForwardSpec() },
            udpFecK = if (useFec) 4 else 0,
            allowRelay = false,
            enableTun = enableVpnMode
        )
        val intent = Intent(context, P2pForegroundService::class.java).apply {
            action = P2pForegroundService.ACTION_START
            putExtra(P2pForegroundService.EXTRA_CONFIG_JSON, cfg.toJson())
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            context.startForegroundService(intent)
        } else {
            context.startService(intent)
        }
        if (enableVpnMode) {
            val prepare = VpnService.prepare(context)
            if (prepare == null) {
                context.startService(
                    Intent(context, P2pVpnService::class.java).apply {
                        action = P2pVpnService.ACTION_START_VPN
                        putExtra(P2pVpnService.EXTRA_ENABLE_FEC, useFec)
                    }
                )
            } else {
                vpnPrepareLauncher.launch(prepare)
            }
        }
    }

    val syncFromController: () -> Unit = {
        val url = bindStore.controllerUrl
        val tok = bindStore.masterToken
        if (url.isNotBlank() && tok.isNotBlank()) {
            scope.launch {
                isSyncing = true
                val okResult = ControllerClient.verifyToken(url, tok)
                if (okResult.getOrDefault(false)) {
                    isBoundVerified = true
                    val devRes = ControllerClient.fetchDevices(url, tok)
                    val linkRes = ControllerClient.fetchLinks(url, tok)
                    val netRes = ControllerClient.fetchNetwork(url, tok)

                    netRes.onSuccess { netJson ->
                        networkConfig = netJson.config
                        if (netJson.config.members.none { it.deviceId == selfDeviceId }) {
                            val modelName = Build.MODEL?.takeIf { it.isNotBlank() } ?: selfDeviceId
                            mutateAndSaveNetwork(url, tok) { fresh ->
                                BindUriParser.ensureMemberRegistered(
                                    config = fresh,
                                    deviceId = selfDeviceId,
                                    deviceName = modelName,
                                    roleHint = "client"
                                )
                            }.onFailure { err ->
                                bannerMessage = "自动注册本机到网络配置失败: ${err.message}" to true
                            }
                        }
                    }

                    devRes.onSuccess { list ->
                        devices = list
                        val availableHosts = list.filterNot {
                            it.deviceId == selfDeviceId && it.os.equals("android", ignoreCase = true)
                        }
                        if (activeHostId.isBlank() || availableHosts.none { it.deviceId == activeHostId }) {
                            val firstOnline = availableHosts.firstOrNull { it.online } ?: availableHosts.firstOrNull()
                            if (firstOnline != null) {
                                activeHostId = firstOnline.deviceId
                                bindStore.activeHostId = firstOnline.deviceId
                            }
                        }
                        if (transferHostId.isBlank() || availableHosts.none { it.deviceId == transferHostId }) {
                            transferHostId = activeHostId
                        }

                        // Auto-start controller-managed P2P service (no manual PSK/peerAddr required).
                        val resolvedTarget = availableHosts.firstOrNull { it.deviceId == activeHostId }
                        val key = "$url|$activeHostId"
                        if (autoStartKey != key && !P2pForegroundService.isEngineActive()) {
                            autoStartKey = key
                            startTunnel(resolvedTarget?.preferredPeerAddr, activeHostId, null)
                        }
                    }
                    linkRes.onSuccess { links = it }

                    if (devRes.isFailure) {
                        bannerMessage = "同步设备失败: ${devRes.exceptionOrNull()?.message}" to true
                    }
                } else {
                    isBoundVerified = false
                    val err = okResult.exceptionOrNull()?.message ?: "Token 校验未通过"
                    bannerMessage = "连接控制中心失败: $err" to true
                }
                isSyncing = false
            }
        }
    }

    val updateFileProxyEnabled: (Boolean, () -> Unit) -> Unit = { enabled, onSuccess ->
        val url = controllerUrl.trim()
        val tok = masterToken.trim()
        if (url.isBlank() || tok.isBlank()) {
            bannerMessage = "请先绑定控制中心后再切换应急文件代理" to true
        } else {
            scope.launch {
                val res = mutateAndSaveNetwork(url, tok) { fresh ->
                    fresh.copy(allowRelay = false, allowFileProxy = enabled)
                }
                res.onSuccess { (_, pushed) ->
                    val label = if (enabled) "已开启应急文件代理（零中继保持关闭）" else "已关闭应急文件代理"
                    bannerMessage = "$label (已推送至 $pushed 台设备)" to false
                    onSuccess()
                }.onFailure { err ->
                    bannerMessage = "更新应急文件代理设置失败: ${err.message}" to true
                }
            }
        }
    }

    val applyBindPayload: (BindPayload) -> Unit = { payload ->
        scope.launch {
            isSyncing = true
            isVerifyingQr = true
            qrBindError = null
            bannerMessage = "正在校验控制中心绑定..." to false
            val verify = ControllerClient.verifyToken(payload.controllerUrl, payload.token)
            if (verify.getOrDefault(false)) {
                bindStore.saveBind(payload)
                controllerUrl = payload.controllerUrl
                masterToken = payload.token
                isBoundVerified = true
                autoStartKey = null
                qrBindError = null
                showQrScanner = false
                showManualBindDialog = false
                bannerMessage = "已绑定控制中心，正在自动建立直连隧道" to false
                syncFromController()
            } else {
                isBoundVerified = false
                val msg = verify.exceptionOrNull()?.message ?: "Token 无效或无法访问控制中心"
                qrBindError = "绑定验证失败: $msg"
                qrVerifyAttemptSeq += 1
                bannerMessage = "绑定失败: $msg" to true
            }
            isVerifyingQr = false
            isSyncing = false
        }
    }

    val stopTunnel: () -> Unit = {
        context.startService(
            Intent(context, P2pForegroundService::class.java).apply {
                action = P2pForegroundService.ACTION_STOP
            }
        )
        context.startService(
            Intent(context, P2pVpnService::class.java).apply {
                action = P2pVpnService.ACTION_STOP_VPN
            }
        )
        sunshineReachable = false
    }

    val openMoonlightApp: (String) -> Unit = { hostName ->
        val launch = context.packageManager.getLaunchIntentForPackage("com.limelight")
        if (launch != null) {
            context.startActivity(launch)
        } else {
            bannerMessage = "未检测到 Moonlight (com.limelight)，请先安装后再添加 127.0.0.1" to true
        }
    }

    val launchMoonlightForHost: (DeviceItem) -> Unit = { host ->
        scope.launch {
            activeHostId = host.deviceId
            bindStore.activeHostId = host.deviceId
            val isControllerMode = controllerUrl.isNotBlank() && masterToken.isNotBlank()

            if (isControllerMode) {
                val saveRes = mutateAndSaveNetwork(controllerUrl, masterToken) { fresh ->
                    BindUriParser.switchSunshineTarget(fresh, selfDeviceId, host.deviceId)
                }
                saveRes.onSuccess { (_, pushed) ->
                    bannerMessage = "已将 Sunshine 目标切换至 ${host.name} (已推送至 $pushed 台设备)" to false
                }.onFailure { err ->
                    networkConfig = BindUriParser.switchSunshineTarget(networkConfig, selfDeviceId, host.deviceId)
                    bannerMessage = "已本地切换目标，推送失败: ${err.message}" to true
                }
            } else {
                networkConfig = BindUriParser.switchSunshineTarget(networkConfig, selfDeviceId, host.deviceId)
            }

            // Only start the engine if it isn't running (or in standalone direct mode).
            // In controller-managed mode, PUT /api/v1/network updates port mappings without
            // tearing down unrelated peer tunnels.
            if (!P2pForegroundService.isEngineActive() || !isControllerMode) {
                autoStartKey = "$controllerUrl|${host.deviceId}"
                startTunnel(host.preferredPeerAddr, host.deviceId, null)
            }

            moonlightGuideHost = host
        }
    }

    LaunchedEffect(Unit) {
        if (bindStore.isBound()) {
            syncFromController()
        }
    }

    LaunchedEffect(controllerUrl, masterToken) {
        if (controllerUrl.isNotBlank() && masterToken.isNotBlank()) {
            var tick = 0
            while (true) {
                val latest = withContext(Dispatchers.IO) {
                    P2pForegroundService.refreshStatus()
                }
                val peerConnected = activeHostId.isNotBlank() && latest.isPeerConnected(activeHostId)
                val shouldProbe = peerConnected && (showHostDetailId != null || tick % 2 == 0)
                if (shouldProbe) {
                    probeSunshine()
                } else if (!peerConnected) {
                    sunshineReachable = false
                }
                tick += 1
                delay(3_000L)
            }
        }
    }

    LaunchedEffect(status.links, showHostDetailId, activeHostId) {
        val targetId = showHostDetailId ?: activeHostId
        if (targetId.isNotBlank() && status.isPeerConnected(targetId)) {
            probeSunshine()
        } else {
            sunshineReachable = false
        }
    }

    LaunchedEffect(deepLinkBind) {
        deepLinkBind?.let { payload ->
            onConsumeDeepLinkBind()
            applyBindPayload(payload)
        }
    }

    if (showQrScanner) {
        QrScannerScreen(
            onBindScanned = { payload -> applyBindPayload(payload) },
            onManualInput = {
                qrBindError = null
                showQrScanner = false
                showManualBindDialog = true
            },
            onBack = {
                qrBindError = null
                showQrScanner = false
            },
            isVerifying = isVerifyingQr,
            externalError = qrBindError,
            verifyAttemptSeq = qrVerifyAttemptSeq
        )
    } else {
        Scaffold(
            containerColor = D1Canvas,
            bottomBar = {
                if (showHostDetailId == null) {
                    Surface(
                        color = D1Card,
                        tonalElevation = 0.dp,
                        shadowElevation = 2.dp
                    ) {
                        Column {
                            HorizontalDivider(color = D1Border, thickness = 0.5.dp)
                            NavigationBar(
                                containerColor = D1Card,
                                tonalElevation = 0.dp
                            ) {
                                val tabs = listOf(
                                    Triple("设备", Icons.Rounded.Devices, Icons.Outlined.Devices),
                                    Triple("传输", Icons.Rounded.SwapVert, Icons.Outlined.SwapVert),
                                    Triple("我的", Icons.Rounded.Person, Icons.Outlined.Person)
                                )
                                tabs.forEachIndexed { idx, (label, selectedIcon, unselectedIcon) ->
                                    val selected = selectedTab == idx
                                    NavigationBarItem(
                                        selected = selected,
                                        onClick = { selectedTab = idx },
                                        icon = {
                                            Icon(
                                                imageVector = if (selected) selectedIcon else unselectedIcon,
                                                contentDescription = label
                                            )
                                        },
                                        label = {
                                            Text(
                                                text = label,
                                                fontSize = 11.sp,
                                                fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal
                                            )
                                        },
                                        colors = NavigationBarItemDefaults.colors(
                                            selectedIconColor = D1Cobalt,
                                            selectedTextColor = D1Cobalt,
                                            indicatorColor = D1CobaltSoft,
                                            unselectedIconColor = D1InkMuted,
                                            unselectedTextColor = D1InkMuted
                                        )
                                    )
                                }
                            }
                        }
                    }
                }
            }
        ) { innerPadding ->
            Column(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(innerPadding)
                    .background(D1Canvas)
            ) {
                bannerMessage?.let { (msg, isError) ->
                    StatusBanner(
                        message = msg,
                        isError = isError,
                        onDismiss = { bannerMessage = null }
                    )
                }

                val detailHost = showHostDetailId?.let { id ->
                    hostDevices.firstOrNull { it.deviceId == id }
                }

                if (detailHost != null) {
                    HostDetailScreen(
                        host = detailHost,
                        link = findLinkForDevice(links, detailHost.deviceId),
                        networkConfig = networkConfig,
                        status = status,
                        sunshineReachable = sunshineReachable,
                        isProbingSunshine = isProbingSunshine,
                        isActiveSunshine = detailHost.deviceId == activeSunshineTargetId || detailHost.deviceId == activeHostId,
                        onBack = { showHostDetailId = null },
                        onLaunchMoonlight = { launchMoonlightForHost(detailHost) },
                        onOpenMoonlightOnly = { openMoonlightApp(detailHost.name) },
                        onCopyLocalAddress = {
                            clipboard.setText(AnnotatedString("127.0.0.1"))
                            bannerMessage = "已复制 127.0.0.1，请在 Moonlight 点「+」手动添加" to false
                        },
                        onRetryDirect = {
                            autoStartKey = "$controllerUrl|${detailHost.deviceId}"
                            startTunnel(detailHost.preferredPeerAddr, detailHost.deviceId, null)
                            bannerMessage = "正在重试与 ${detailHost.name} 的直连打洞..." to false
                        },
                        onProbeSunshine = probeSunshine,
                        onOpenFiles = {
                            transferHostId = detailHost.deviceId
                            showHostDetailId = null
                            selectedTab = 1
                        },
                        onPowerFeedback = { msg, err ->
                            bannerMessage = msg to err
                        }
                    )
                } else {
                    when (selectedTab) {
                        0 -> DevicesTab(
                            hosts = hostDevices,
                            links = links,
                            isBound = bindStore.isBound(),
                            isBoundVerified = isBoundVerified,
                            isSyncing = isSyncing,
                            activeSunshineHostId = activeSunshineTargetId ?: activeHostId,
                            onScanBind = {
                                qrBindError = null
                                showQrScanner = true
                            },
                            onManualBind = { showManualBindDialog = true },
                            onPasteBind = { payload -> applyBindPayload(payload) },
                            onRefresh = {
                                syncFromController()
                                if (activeHostId.isNotBlank() && status.isPeerConnected(activeHostId)) {
                                    probeSunshine()
                                }
                            },
                            onSelectHost = { host -> showHostDetailId = host.deviceId },
                            onError = { msg -> bannerMessage = msg to true }
                        )

                        1 -> TransferTab(
                            hosts = hostDevices,
                            selectedHostId = transferHostId.ifBlank { activeHostId },
                            onSelectHost = { transferHostId = it },
                            status = status,
                            controllerUrl = controllerUrl,
                            masterToken = masterToken,
                            networkConfig = networkConfig,
                            onEnableFileProxy = { onDone -> updateFileProxyEnabled(true, onDone) },
                            transfers = transfers,
                            onAddTransfer = { rec ->
                                transfers = listOf(rec) + transfers.take(19)
                            },
                            onUpdateTransfer = { id, statusText, detail, progressPct, speedText ->
                                transfers = transfers.map { item ->
                                    if (item.id == id) {
                                        item.copy(
                                            status = statusText,
                                            detail = detail,
                                            progressPct = progressPct,
                                            speedText = speedText
                                        )
                                    } else {
                                        item
                                    }
                                }
                            },
                            onNotify = { msg, err -> bannerMessage = msg to err }
                        )

                        else -> ProfileTab(
                            controllerUrl = controllerUrl,
                            hasToken = masterToken.isNotBlank(),
                            isBoundVerified = isBoundVerified,
                            deviceId = selfDeviceId,
                            status = status,
                            links = links,
                            enableVpnMode = enableVpnMode,
                            onToggleVpnMode = { checked ->
                                if (checked) {
                                    val prepare = VpnService.prepare(context)
                                    if (prepare != null) {
                                        vpnPrepareLauncher.launch(prepare)
                                    } else {
                                        enableVpnMode = true
                                        bindStore.enableVpnMode = true
                                        if (status.isPeerConnected(activeHostId)) {
                                            context.startService(
                                                Intent(context, P2pVpnService::class.java).apply {
                                                    action = P2pVpnService.ACTION_START_VPN
                                                    putExtra(P2pVpnService.EXTRA_ENABLE_FEC, enableFec)
                                                }
                                            )
                                        }
                                    }
                                } else {
                                    enableVpnMode = false
                                    bindStore.enableVpnMode = false
                                    context.startService(
                                        Intent(context, P2pVpnService::class.java).apply {
                                            action = P2pVpnService.ACTION_STOP_VPN
                                        }
                                    )
                                }
                            },
                            enableFec = enableFec,
                            onToggleFec = { checked ->
                                enableFec = checked
                                bindStore.enableFec = checked
                                if (P2pForegroundService.isEngineActive()) {
                                    startTunnel(null, activeHostId, checked)
                                } else if (enableVpnMode) {
                                    context.startService(
                                        Intent(context, P2pVpnService::class.java).apply {
                                            action = P2pVpnService.ACTION_START_VPN
                                            putExtra(P2pVpnService.EXTRA_ENABLE_FEC, checked)
                                        }
                                    )
                                }
                            },
                            allowFileProxy = networkConfig.allowFileProxy,
                            onToggleFileProxy = { checked -> updateFileProxyEnabled(checked) {} },
                            onScanBind = {
                                qrBindError = null
                                showQrScanner = true
                            },
                            onManualBind = { showManualBindDialog = true },
                            onDisconnectBind = {
                                stopTunnel()
                                bindStore.clearBind()
                                controllerUrl = ""
                                masterToken = ""
                                activeHostId = ""
                                transferHostId = ""
                                autoStartKey = null
                                isBoundVerified = false
                                devices = emptyList()
                                links = emptyList()
                                networkConfig = NetworkConfig()
                                bannerMessage = "已解除控制中心绑定" to false
                            },
                            onConnectTunnel = { startTunnel(null, activeHostId, null) },
                            onStopTunnel = stopTunnel,
                            onRefreshMetrics = {
                                scope.launch(Dispatchers.IO) {
                                    P2pForegroundService.refreshStatus()
                                }
                                syncFromController()
                                if (activeHostId.isNotBlank() && status.isPeerConnected(activeHostId)) {
                                    probeSunshine()
                                }
                            }
                        )
                    }
                }
            }
        }
    }

    moonlightGuideHost?.let { target ->
        MoonlightAddressDialog(
            hostName = target.name.ifBlank { target.deviceId },
            isDirectConnected = status.isPeerConnected(target.deviceId),
            sunshineReachable = sunshineReachable,
            onCopyAddress = {
                clipboard.setText(AnnotatedString("127.0.0.1"))
                bannerMessage = "已复制 127.0.0.1，请在 Moonlight 点右上角「+」手动添加" to false
            },
            onOpenMoonlight = {
                moonlightGuideHost = null
                openMoonlightApp(target.name)
            },
            onDismiss = { moonlightGuideHost = null }
        )
    }

    if (showManualBindDialog) {
        ManualBindDialog(
            initialControllerUrl = controllerUrl,
            initialToken = masterToken,
            initialPeerAddr = peerAddr,
            initialPskB64 = pskB64,
            onDismiss = { showManualBindDialog = false },
            onSave = { url, tok, peer, psk ->
                peerAddr = peer.trim()
                pskB64 = psk.trim()
                bindStore.peerAddr = peer.trim()
                bindStore.pskB64 = psk.trim()

                val candidateJson = org.json.JSONObject()
                    .put("controller_url", url.trim())
                    .put("token", tok.trim())
                    .toString()
                val candidate = BindUriParser.parseJson(candidateJson)
                if (candidate != null) {
                    applyBindPayload(candidate)
                } else if (url.isBlank() && tok.isBlank()) {
                    showManualBindDialog = false
                    bannerMessage = "已保存本地直连参数" to false
                } else {
                    bannerMessage = "控制中心地址须为 http:// 或 https:// 且 Token 不能为空" to true
                }
            }
        )
    }
}

@Composable
private fun StatusBanner(
    message: String,
    isError: Boolean,
    onDismiss: () -> Unit
) {
    Surface(
        color = if (isError) D1DangerSoft else D1CobaltSoft,
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 6.dp),
        shape = RoundedCornerShape(12.dp),
        border = BorderStroke(1.dp, if (isError) Color(0xFFFECACA) else Color(0xFFBFDBFE))
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically
        ) {
            Text(
                text = message,
                color = if (isError) D1Danger else D1Cobalt,
                fontSize = 12.sp,
                fontWeight = FontWeight.Medium,
                modifier = Modifier.weight(1f)
            )
            IconButton(onClick = onDismiss, modifier = Modifier.size(24.dp)) {
                Icon(
                    imageVector = Icons.Rounded.Close,
                    contentDescription = "关闭",
                    tint = if (isError) D1Danger else D1Cobalt,
                    modifier = Modifier.size(16.dp)
                )
            }
        }
    }
}

// ============================================================
// Tab 1 — 设备 (可控设备)
// ============================================================
@Composable
private fun DevicesTab(
    hosts: List<DeviceItem>,
    links: List<LinkItem>,
    isBound: Boolean,
    isBoundVerified: Boolean,
    isSyncing: Boolean,
    activeSunshineHostId: String,
    onScanBind: () -> Unit,
    onManualBind: () -> Unit,
    onPasteBind: (BindPayload) -> Unit,
    onRefresh: () -> Unit,
    onSelectHost: (DeviceItem) -> Unit,
    onError: (String) -> Unit
) {
    val clipboard = LocalClipboardManager.current
    val onlineHosts = remember(hosts) { hosts.filter { it.online } }
    val offlineHosts = remember(hosts) { hosts.filterNot { it.online } }
    var offlineExpanded by remember { mutableStateOf(false) }

    Column(modifier = Modifier.fillMaxSize()) {
        // Top Header Bar
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(start = 18.dp, end = 8.dp, top = 16.dp, bottom = 10.dp),
            verticalAlignment = Alignment.CenterVertically
        ) {
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = "可控设备",
                    fontSize = 24.sp,
                    fontWeight = FontWeight.Bold,
                    color = D1InkPrimary
                )
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp)
                ) {
                    Box(
                        modifier = Modifier
                            .size(7.dp)
                            .clip(CircleShape)
                            .background(if (isBoundVerified) D1Green else D1InkMuted)
                    )
                    Text(
                        text = when {
                            isSyncing -> "正在同步设备..."
                            isBoundVerified -> "零中继直连 · ${onlineHosts.size} 台在线"
                            isBound -> "已保存绑定 · 点击刷新"
                            else -> "尚未绑定控制中心"
                        },
                        fontSize = 12.sp,
                        color = D1InkSecondary,
                        style = TnumStyle
                    )
                }
            }
            if (isBound) {
                IconButton(onClick = onRefresh) {
                    if (isSyncing) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(18.dp),
                            strokeWidth = 2.dp,
                            color = D1Cobalt
                        )
                    } else {
                        Icon(
                            imageVector = Icons.Rounded.Refresh,
                            contentDescription = "刷新",
                            tint = D1InkSecondary
                        )
                    }
                }
            }
            Surface(
                shape = RoundedCornerShape(12.dp),
                color = D1CobaltSoft,
                modifier = Modifier
                    .padding(end = 8.dp)
                    .clickable(onClick = onScanBind)
            ) {
                Row(
                    modifier = Modifier.padding(horizontal = 10.dp, vertical = 7.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp)
                ) {
                    Icon(
                        imageVector = Icons.Rounded.QrCodeScanner,
                        contentDescription = "扫码绑定",
                        tint = D1Cobalt,
                        modifier = Modifier.size(18.dp)
                    )
                    Text(
                        text = "扫码绑定",
                        color = D1Cobalt,
                        fontSize = 12.sp,
                        fontWeight = FontWeight.SemiBold
                    )
                }
            }
        }

        LazyColumn(
            modifier = Modifier.fillMaxSize(),
            contentPadding = PaddingValues(horizontal = 16.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            if (!isBound && hosts.isEmpty()) {
                item {
                    UnboundWelcomeCard(
                        onScanBind = onScanBind,
                        onPasteBind = {
                            val raw = clipboard.getText()?.text.orEmpty()
                            val parsed = BindUriParser.parse(raw)
                            if (parsed != null) {
                                onPasteBind(parsed)
                            } else {
                                onError("剪贴板中未检测到有效的 p2p-remote://bind 链接")
                            }
                        },
                        onManualBind = onManualBind
                    )
                }
            } else {
                // Online Section
                item {
                    Text(
                        text = "在线 (${onlineHosts.size})",
                        fontSize = 13.sp,
                        fontWeight = FontWeight.SemiBold,
                        color = D1InkSecondary,
                        style = TnumStyle,
                        modifier = Modifier.padding(horizontal = 4.dp, vertical = 2.dp)
                    )
                }

                if (onlineHosts.isEmpty()) {
                    item {
                        D1SurfaceCard {
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(18.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp)
                            ) {
                                Icon(
                                    imageVector = Icons.Rounded.Computer,
                                    contentDescription = null,
                                    tint = D1InkMuted,
                                    modifier = Modifier.size(28.dp)
                                )
                                Column {
                                    Text(
                                        text = "暂无在线主机",
                                        fontSize = 14.sp,
                                        fontWeight = FontWeight.SemiBold,
                                        color = D1InkPrimary
                                    )
                                    Text(
                                        text = "请在 Windows / Linux 主机运行安装配对命令",
                                        fontSize = 12.sp,
                                        color = D1InkMuted
                                    )
                                }
                            }
                        }
                    }
                } else {
                    items(onlineHosts, key = { it.deviceId }) { host ->
                        HostCard(
                            host = host,
                            link = findLinkForDevice(links, host.deviceId),
                            isActiveSunshine = host.deviceId == activeSunshineHostId,
                            onClick = { onSelectHost(host) }
                        )
                    }
                }

                // Collapsible Offline Section
                if (offlineHosts.isNotEmpty()) {
                    item {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .clip(RoundedCornerShape(10.dp))
                                .clickable { offlineExpanded = !offlineExpanded }
                                .padding(horizontal = 4.dp, vertical = 6.dp),
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Text(
                                text = "离线 (${offlineHosts.size})",
                                fontSize = 13.sp,
                                fontWeight = FontWeight.SemiBold,
                                color = D1InkMuted,
                                style = TnumStyle,
                                modifier = Modifier.weight(1f)
                            )
                            Icon(
                                imageVector = if (offlineExpanded) Icons.Rounded.ExpandLess else Icons.Rounded.ExpandMore,
                                contentDescription = null,
                                tint = D1InkMuted,
                                modifier = Modifier.size(20.dp)
                            )
                        }
                    }
                    if (offlineExpanded) {
                        items(offlineHosts, key = { it.deviceId }) { host ->
                            HostCard(
                                host = host,
                                link = findLinkForDevice(links, host.deviceId),
                                isActiveSunshine = host.deviceId == activeSunshineHostId,
                                onClick = { onSelectHost(host) }
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun UnboundWelcomeCard(
    onScanBind: () -> Unit,
    onPasteBind: () -> Unit,
    onManualBind: () -> Unit
) {
    D1SurfaceCard {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(24.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            Surface(
                shape = RoundedCornerShape(16.dp),
                color = D1CobaltSoft,
                modifier = Modifier.size(64.dp)
            ) {
                Box(contentAlignment = Alignment.Center) {
                    Icon(
                        imageVector = Icons.Rounded.QrCodeScanner,
                        contentDescription = null,
                        tint = D1Cobalt,
                        modifier = Modifier.size(32.dp)
                    )
                }
            }
            Text(
                text = "扫码绑定你的控制中心",
                fontSize = 18.sp,
                fontWeight = FontWeight.Bold,
                color = D1InkPrimary
            )
            Text(
                text = "扫描 Web 控制台「安装配对」二维码，即可一键同步多台 Windows / Linux 主机，零中继 IPv6/IPv4 直连。",
                fontSize = 13.sp,
                color = D1InkSecondary,
                textAlign = TextAlign.Center,
                lineHeight = 19.sp
            )
            Button(
                onClick = onScanBind,
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(14.dp),
                colors = ButtonDefaults.buttonColors(containerColor = D1Cobalt)
            ) {
                Icon(Icons.Rounded.QrCodeScanner, contentDescription = null, modifier = Modifier.size(18.dp))
                Spacer(Modifier.width(8.dp))
                Text("扫码绑定", fontWeight = FontWeight.SemiBold)
            }
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(10.dp)
            ) {
                OutlinedButton(
                    onClick = onPasteBind,
                    modifier = Modifier.weight(1f),
                    shape = RoundedCornerShape(14.dp),
                    border = BorderStroke(1.dp, D1Border)
                ) {
                    Icon(
                        Icons.Rounded.ContentPaste,
                        contentDescription = null,
                        modifier = Modifier.size(16.dp),
                        tint = D1InkSecondary
                    )
                    Spacer(Modifier.width(4.dp))
                    Text("粘贴链接", color = D1InkPrimary, fontSize = 13.sp)
                }
                OutlinedButton(
                    onClick = onManualBind,
                    modifier = Modifier.weight(1f),
                    shape = RoundedCornerShape(14.dp),
                    border = BorderStroke(1.dp, D1Border)
                ) {
                    Icon(
                        Icons.Rounded.Edit,
                        contentDescription = null,
                        modifier = Modifier.size(16.dp),
                        tint = D1InkSecondary
                    )
                    Spacer(Modifier.width(4.dp))
                    Text("手动填写", color = D1InkPrimary, fontSize = 13.sp)
                }
            }
        }
    }
}

@Composable
private fun HostCard(
    host: DeviceItem,
    link: LinkItem?,
    isActiveSunshine: Boolean,
    onClick: () -> Unit
) {
    val pathLabel = when {
        !host.online -> "离线"
        link != null && link.isIpv6 -> "IPv6"
        link != null -> "IPv4"
        host.bestIpv6 != null -> "IPv6"
        else -> "IPv4"
    }
    val rttLabel = link?.rttMs?.takeIf { it > 0.0 }?.let { String.format(Locale.US, "%.0f ms", it) }

    D1SurfaceCard(
        modifier = Modifier
            .fillMaxWidth()
            .clickable(onClick = onClick)
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(14.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            // Sleek cobalt-slate desktop mini thumbnail
            Box(
                modifier = Modifier
                    .width(74.dp)
                    .height(50.dp)
                    .clip(RoundedCornerShape(10.dp))
                    .background(
                        if (host.online) {
                            Brush.linearGradient(listOf(Color(0xFF1E3A8A), Color(0xFF2563EB)))
                        } else {
                            Brush.linearGradient(listOf(Color(0xFF94A3B8), Color(0xFFCBD5E1)))
                        }
                    ),
                contentAlignment = Alignment.Center
            ) {
                Icon(
                    imageVector = osIcon(host.os),
                    contentDescription = host.os,
                    tint = Color.White.copy(alpha = 0.92f),
                    modifier = Modifier.size(24.dp)
                )
            }

            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(4.dp)
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp)
                ) {
                    Text(
                        text = host.name.ifBlank { host.deviceId },
                        fontSize = 15.sp,
                        fontWeight = FontWeight.SemiBold,
                        color = D1InkPrimary,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false)
                    )
                    if (isActiveSunshine && host.online) {
                        Surface(
                            shape = RoundedCornerShape(6.dp),
                            color = D1CobaltSoft
                        ) {
                            Text(
                                text = "当前串流",
                                color = D1Cobalt,
                                fontSize = 10.sp,
                                fontWeight = FontWeight.SemiBold,
                                modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp)
                            )
                        }
                    }
                }
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp)
                ) {
                    Box(
                        modifier = Modifier
                            .size(7.dp)
                            .clip(CircleShape)
                            .background(if (host.online) D1Green else D1InkMuted)
                    )
                    Text(
                        text = if (host.online) "在线 · $pathLabel" else "离线",
                        fontSize = 12.sp,
                        color = if (host.online) D1Green else D1InkMuted,
                        fontWeight = FontWeight.Medium
                    )
                    if (host.online && rttLabel != null) {
                        Text(
                            text = "· $rttLabel",
                            fontSize = 12.sp,
                            color = D1InkSecondary,
                            style = TnumStyle
                        )
                    }
                }
                Text(
                    text = host.os.replaceFirstChar { it.uppercase() } +
                        (host.virtualIp?.let { " · $it" } ?: "") +
                        (if (host.natType.isNotBlank()) " · ${host.natType}" else ""),
                    fontSize = 11.sp,
                    color = D1InkMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    style = TnumStyle
                )
            }

            Icon(
                imageVector = Icons.Rounded.ChevronRight,
                contentDescription = null,
                tint = D1InkMuted
            )
        }
    }
}

// ============================================================
// Host Detail View
// ============================================================
@Composable
private fun HostDetailScreen(
    host: DeviceItem,
    link: LinkItem?,
    networkConfig: NetworkConfig,
    status: P2pStatus,
    sunshineReachable: Boolean?,
    isProbingSunshine: Boolean,
    isActiveSunshine: Boolean,
    onBack: () -> Unit,
    onLaunchMoonlight: () -> Unit,
    onOpenMoonlightOnly: () -> Unit,
    onCopyLocalAddress: () -> Unit,
    onRetryDirect: () -> Unit,
    onProbeSunshine: () -> Unit,
    onOpenFiles: () -> Unit,
    onPowerFeedback: (String, Boolean) -> Unit
) {
    val scope = rememberCoroutineScope()
    var showPortsDialog by remember { mutableStateOf(false) }
    var pendingPowerAction by remember { mutableStateOf<String?>(null) }

    val isDirectConnected = status.isPeerConnected(host.deviceId)
    val pathLabel = when {
        link != null && link.isIpv6 -> "IPv6 直连"
        link != null -> "IPv4 直连"
        host.bestIpv6 != null -> "IPv6 候选"
        else -> "IPv4 候选"
    }
    val rttText = status.stats?.rttMs?.let { String.format(Locale.US, "%.1f ms", it) }
        ?: link?.rttMs?.takeIf { it > 0.0 }?.let { String.format(Locale.US, "%.1f ms", it) }
        ?: "-- ms"
    val hostRules = remember(networkConfig, host.deviceId) {
        networkConfig.portMappings.filter { it.targetDeviceId == host.deviceId && it.enabled }
    }

    Column(modifier = Modifier.fillMaxSize()) {
        // Detail Top Bar
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 8.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically
        ) {
            IconButton(onClick = onBack) {
                Icon(
                    imageVector = Icons.AutoMirrored.Rounded.ArrowBack,
                    contentDescription = "返回",
                    tint = D1InkPrimary
                )
            }
            Text(
                text = host.name.ifBlank { host.deviceId },
                fontSize = 18.sp,
                fontWeight = FontWeight.Bold,
                color = D1InkPrimary,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f)
            )
            Surface(
                shape = RoundedCornerShape(999.dp),
                color = if (host.online) D1GreenSoft else Color(0xFFF1F5F9),
                modifier = Modifier.padding(end = 10.dp)
            ) {
                Text(
                    text = if (host.online) "● 在线" else "● 离线",
                    color = if (host.online) D1Green else D1InkMuted,
                    fontSize = 11.sp,
                    fontWeight = FontWeight.SemiBold,
                    modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp)
                )
            }
        }

        LazyColumn(
            modifier = Modifier.fillMaxSize(),
            contentPadding = PaddingValues(horizontal = 16.dp, vertical = 6.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            // Crisp Desktop Preview Banner
            item {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(172.dp)
                        .clip(RoundedCornerShape(16.dp))
                        .background(
                            if (host.online) {
                                Brush.linearGradient(listOf(Color(0xFF0F172A), Color(0xFF1E3A8A), Color(0xFF2563EB)))
                            } else {
                                Brush.linearGradient(listOf(Color(0xFF64748B), Color(0xFF94A3B8)))
                            }
                        )
                        .padding(18.dp)
                ) {
                    Column(
                        modifier = Modifier.align(Alignment.Center),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        Icon(
                            imageVector = osIcon(host.os),
                            contentDescription = null,
                            tint = Color.White.copy(alpha = 0.9f),
                            modifier = Modifier.size(46.dp)
                        )
                        Text(
                            text = if (isActiveSunshine) "当前 Sunshine 串流目标" else host.os.replaceFirstChar { it.uppercase() } + " 远程主机",
                            color = Color.White.copy(alpha = 0.92f),
                            fontSize = 13.sp,
                            fontWeight = FontWeight.Medium
                        )
                    }
                    Surface(
                        shape = RoundedCornerShape(999.dp),
                        color = Color(0x550F172A),
                        modifier = Modifier.align(Alignment.BottomStart)
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 10.dp, vertical = 5.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp)
                        ) {
                            Box(
                                modifier = Modifier
                                    .size(7.dp)
                                    .clip(CircleShape)
                                    .background(if (host.online) Color(0xFF4ADE80) else Color(0xFFCBD5E1))
                            )
                            Text(
                                text = if (host.online) "在线 · $pathLabel · $rttText" else "主机离线",
                                color = Color.White,
                                fontSize = 11.sp,
                                fontWeight = FontWeight.Medium,
                                style = TnumStyle
                            )
                        }
                    }
                }
            }

            // Direct Tunnel Status & Sunshine Probe Card
            item {
                D1SurfaceCard {
                    Column(
                        modifier = Modifier.padding(14.dp),
                        verticalArrangement = Arrangement.spacedBy(10.dp)
                    ) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            Box(
                                modifier = Modifier
                                    .size(8.dp)
                                    .clip(CircleShape)
                                    .background(if (isDirectConnected) D1Green else D1Amber)
                            )
                            Text(
                                text = if (isDirectConnected) "● 直连已建立" else "正在自动打洞连接...",
                                fontSize = 13.sp,
                                fontWeight = FontWeight.SemiBold,
                                color = if (isDirectConnected) D1Green else D1Amber,
                                modifier = Modifier.weight(1f)
                            )
                            if (!isDirectConnected) {
                                OutlinedButton(
                                    onClick = onRetryDirect,
                                    shape = RoundedCornerShape(10.dp),
                                    border = BorderStroke(1.dp, D1Border),
                                    contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp)
                                ) {
                                    Text("重试直连", fontSize = 11.sp, color = D1Cobalt)
                                }
                            } else {
                                TextButton(
                                    onClick = onProbeSunshine,
                                    contentPadding = PaddingValues(horizontal = 6.dp, vertical = 2.dp)
                                ) {
                                    Text(
                                        text = if (isProbingSunshine) "探测中..." else "重新探测",
                                        fontSize = 11.sp,
                                        color = D1Cobalt
                                    )
                                }
                            }
                        }

                        Surface(
                            shape = RoundedCornerShape(10.dp),
                            color = when {
                                isDirectConnected && sunshineReachable == true -> D1GreenSoft
                                isDirectConnected && sunshineReachable == false -> D1AmberSoft
                                else -> D1Canvas
                            },
                            border = BorderStroke(
                                1.dp,
                                when {
                                    isDirectConnected && sunshineReachable == true -> Color(0xFFBBF7D0)
                                    isDirectConnected && sunshineReachable == false -> Color(0xFFFDE68A)
                                    else -> D1Border
                                }
                            ),
                            modifier = Modifier.fillMaxWidth()
                        ) {
                            Row(
                                modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp)
                            ) {
                                Icon(
                                    imageVector = when {
                                        isDirectConnected && sunshineReachable == true -> Icons.Rounded.CheckCircle
                                        isDirectConnected && sunshineReachable == false -> Icons.Rounded.WarningAmber
                                        else -> Icons.Rounded.Lan
                                    },
                                    contentDescription = null,
                                    tint = when {
                                        isDirectConnected && sunshineReachable == true -> D1Green
                                        isDirectConnected && sunshineReachable == false -> D1Amber
                                        else -> D1InkMuted
                                    },
                                    modifier = Modifier.size(16.dp)
                                )
                                Text(
                                    text = when {
                                        isDirectConnected && sunshineReachable == true -> "✓ 已检测到 Sunshine（127.0.0.1:47989 可达）"
                                        isDirectConnected && isProbingSunshine -> "正在探测本机 Sunshine（127.0.0.1:47989）..."
                                        isDirectConnected && sunshineReachable == false -> "直连已通，但未检测到 127.0.0.1:47989（请确认电脑已启动 Sunshine）"
                                        else -> "等待直连建立后自动映射"
                                    },
                                    fontSize = 11.sp,
                                    fontWeight = FontWeight.Medium,
                                    color = when {
                                        isDirectConnected && sunshineReachable == true -> D1Green
                                        isDirectConnected && sunshineReachable == false -> D1Amber
                                        else -> D1InkSecondary
                                    }
                                )
                            }
                        }
                    }
                }
            }

            // Sleek Moonlight Local Address Card
            item {
                D1SurfaceCard {
                    Column(
                        modifier = Modifier.padding(14.dp),
                        verticalArrangement = Arrangement.spacedBy(10.dp)
                    ) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                Text(
                                    text = "Moonlight 连接地址",
                                    fontSize = 12.sp,
                                    color = D1InkSecondary,
                                    fontWeight = FontWeight.Medium
                                )
                                Text(
                                    text = "127.0.0.1",
                                    fontSize = 22.sp,
                                    fontWeight = FontWeight.Bold,
                                    color = D1InkPrimary,
                                    fontFamily = FontFamily.Monospace,
                                    style = TnumStyle
                                )
                            }
                            Surface(
                                shape = RoundedCornerShape(8.dp),
                                color = D1CobaltSoft
                            ) {
                                Text(
                                    text = "免 VPN 本机映射",
                                    color = D1Cobalt,
                                    fontSize = 10.sp,
                                    fontWeight = FontWeight.SemiBold,
                                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp)
                                )
                            }
                        }
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(10.dp)
                        ) {
                            OutlinedButton(
                                onClick = onCopyLocalAddress,
                                modifier = Modifier.weight(1f),
                                shape = RoundedCornerShape(12.dp),
                                border = BorderStroke(1.dp, D1Border)
                            ) {
                                Icon(
                                    imageVector = Icons.Rounded.ContentCopy,
                                    contentDescription = null,
                                    tint = D1Cobalt,
                                    modifier = Modifier.size(16.dp)
                                )
                                Spacer(Modifier.width(6.dp))
                                Text("复制 127.0.0.1", fontSize = 12.sp, color = D1InkPrimary, fontWeight = FontWeight.SemiBold)
                            }
                            Button(
                                onClick = onOpenMoonlightOnly,
                                modifier = Modifier.weight(1f),
                                shape = RoundedCornerShape(12.dp),
                                colors = ButtonDefaults.buttonColors(containerColor = D1Cobalt)
                            ) {
                                Icon(
                                    imageVector = Icons.Rounded.PlayArrow,
                                    contentDescription = null,
                                    modifier = Modifier.size(16.dp)
                                )
                                Spacer(Modifier.width(4.dp))
                                Text("打开 Moonlight", fontSize = 12.sp, fontWeight = FontWeight.SemiBold)
                            }
                        }
                        Text(
                            text = "在 Moonlight 点右上角「+」手动添加 127.0.0.1（自动发现不支持本机回环地址），首次配对需在电脑 Sunshine 输入 4 位 PIN",
                            fontSize = 11.sp,
                            color = D1InkSecondary,
                            lineHeight = 16.sp
                        )
                    }
                }
            }

            // Primary Launch Moonlight CTA
            item {
                Button(
                    onClick = onLaunchMoonlight,
                    enabled = host.online,
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(52.dp),
                    shape = RoundedCornerShape(14.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = D1Cobalt,
                        disabledContainerColor = Color(0xFFCBD5E1)
                    )
                ) {
                    Icon(
                        imageVector = Icons.Rounded.PlayArrow,
                        contentDescription = null,
                        modifier = Modifier.size(22.dp)
                    )
                    Spacer(Modifier.width(8.dp))
                    Text(
                        text = if (isActiveSunshine) "启动 Moonlight" else "切换并启动 Moonlight",
                        fontSize = 15.sp,
                        fontWeight = FontWeight.SemiBold
                    )
                }
            }

            // 4 Quick Tool Buttons
            item {
                D1SurfaceCard {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(vertical = 14.dp, horizontal = 8.dp),
                        horizontalArrangement = Arrangement.SpaceEvenly
                    ) {
                        QuickToolButton(
                            icon = Icons.Rounded.FolderOpen,
                            label = "文件传输",
                            tint = D1Cobalt,
                            bg = D1CobaltSoft,
                            onClick = onOpenFiles
                        )
                        QuickToolButton(
                            icon = Icons.Rounded.Lan,
                            label = "端口映射",
                            tint = D1Green,
                            bg = D1GreenSoft,
                            onClick = { showPortsDialog = true }
                        )
                        QuickToolButton(
                            icon = Icons.Rounded.RestartAlt,
                            label = "重启",
                            tint = D1Amber,
                            bg = D1AmberSoft,
                            onClick = { pendingPowerAction = "reboot" }
                        )
                        QuickToolButton(
                            icon = Icons.Rounded.PowerSettingsNew,
                            label = "关机",
                            tint = D1Danger,
                            bg = D1DangerSoft,
                            onClick = { pendingPowerAction = "shutdown" }
                        )
                    }
                }
            }

            // Host Details Card
            item {
                D1SurfaceCard {
                    Column(
                        modifier = Modifier.padding(16.dp),
                        verticalArrangement = Arrangement.spacedBy(10.dp)
                    ) {
                        Text(
                            text = "主机信息",
                            fontSize = 14.sp,
                            fontWeight = FontWeight.SemiBold,
                            color = D1InkPrimary
                        )
                        MetricRow("设备 ID", host.deviceId)
                        MetricRow("系统架构", "${host.os} / ${host.arch.ifBlank { "-" }}")
                        MetricRow("NAT 类型", host.natType.ifBlank { "-" })
                        MetricRow("IPv6 候选", host.bestIpv6 ?: "未探测")
                        MetricRow("IPv4 候选", host.bestIpv4 ?: "未探测")
                        MetricRow("虚拟 IP", host.virtualIp ?: "免 VPN 模式")
                        MetricRow("生效映射规则", "${hostRules.size} 条")
                    }
                }
            }
        }
    }

    if (showPortsDialog) {
        AlertDialog(
            onDismissRequest = { showPortsDialog = false },
            containerColor = D1Card,
            title = { Text("端口映射 (${hostRules.size})", fontWeight = FontWeight.Bold) },
            text = {
                if (hostRules.isEmpty()) {
                    Text(
                        "当前没有指向该主机的自定义规则。点击「启动 Moonlight」会自动下发 7 条 Sunshine 预设规则。",
                        color = D1InkSecondary,
                        fontSize = 13.sp
                    )
                } else {
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        hostRules.forEach { rule ->
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.SpaceBetween
                            ) {
                                Text(rule.name, fontSize = 12.sp, color = D1InkPrimary)
                                Text(
                                    text = "${rule.proto.uppercase()} ${rule.listenAddr}",
                                    fontSize = 11.sp,
                                    color = D1InkSecondary,
                                    style = TnumStyle
                                )
                            }
                        }
                    }
                }
            },
            confirmButton = {
                TextButton(onClick = { showPortsDialog = false }) {
                    Text("关闭", color = D1Cobalt)
                }
            }
        )
    }

    pendingPowerAction?.let { action ->
        val label = if (action == "reboot") "重启" else "关机"
        AlertDialog(
            onDismissRequest = { pendingPowerAction = null },
            containerColor = D1Card,
            title = { Text("二次确认远程$label", fontWeight = FontWeight.Bold, color = D1InkPrimary) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = "确定向「${host.name}」发送 5 秒延迟$label 指令吗？请确认远端未运行未保存的重要任务。",
                        fontSize = 13.sp,
                        color = D1InkSecondary
                    )
                    Surface(
                        color = D1AmberSoft,
                        shape = RoundedCornerShape(10.dp),
                        border = BorderStroke(1.dp, Color(0xFFFDE68A))
                    ) {
                        Text(
                            text = "安全提示：若远端 Agent 处于演练模式，回执会标注 dry_run=true，不会实际触发电源操作。",
                            fontSize = 11.sp,
                            color = D1Amber,
                            modifier = Modifier.padding(10.dp)
                        )
                    }
                }
            },
            confirmButton = {
                Button(
                    onClick = {
                        pendingPowerAction = null
                        scope.launch {
                            if (!P2pForegroundService.isEngineActive()) {
                                onPowerFeedback("尚未建立加密直连隧道，无法发送$label 指令", true)
                            } else if (!status.isPeerConnected(host.deviceId)) {
                                onPowerFeedback("当前未与「${host.name}」建立直连隧道，已拒绝发送$label 指令", true)
                            } else {
                                val raw = withContext(Dispatchers.IO) {
                                    P2pForegroundService.withActiveHandle { h ->
                                        P2pNative.nativePowerActionPeer(h, host.deviceId, action, 5, "ok")
                                    }
                                }
                                if (raw == null) {
                                    onPowerFeedback("直连隧道已断开，无法发送$label 指令", true)
                                } else {
                                    val parsed = runCatching { P2pJsonParser.parsePowerResult(raw) }.getOrNull()
                                    if (parsed != null) {
                                        if (parsed.accepted) {
                                            val dryNote = if (parsed.dryRun) " (dry_run 演练)" else ""
                                            onPowerFeedback("$label 指令已回执$dryNote: ${parsed.executedCommand}", false)
                                        } else {
                                            val reason = parsed.error ?: parsed.message.ifBlank { "code=${parsed.errorCode}" }
                                            onPowerFeedback("$label 指令被拒绝: $reason", true)
                                        }
                                    } else {
                                        onPowerFeedback("$label 指令回执: $raw", false)
                                    }
                                }
                            }
                        }
                    },
                    colors = ButtonDefaults.buttonColors(containerColor = if (action == "reboot") D1Amber else D1Danger)
                ) {
                    Text("确认 5s 后$label")
                }
            },
            dismissButton = {
                TextButton(onClick = { pendingPowerAction = null }) {
                    Text("取消", color = D1InkSecondary)
                }
            }
        )
    }
}

@Composable
private fun QuickToolButton(
    icon: ImageVector,
    label: String,
    tint: Color,
    bg: Color,
    onClick: () -> Unit
) {
    Column(
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(6.dp),
        modifier = Modifier
            .clip(RoundedCornerShape(12.dp))
            .clickable(onClick = onClick)
            .padding(horizontal = 10.dp, vertical = 4.dp)
    ) {
        Surface(
            shape = CircleShape,
            color = bg,
            modifier = Modifier.size(46.dp)
        ) {
            Box(contentAlignment = Alignment.Center) {
                Icon(imageVector = icon, contentDescription = label, tint = tint, modifier = Modifier.size(22.dp))
            }
        }
        Text(
            text = label,
            fontSize = 12.sp,
            color = D1InkPrimary,
            fontWeight = FontWeight.Medium
        )
    }
}

// ============================================================
// Tab 2 — 传输 (文件传输 · 直连 + 应急文件代理双通道)
// ============================================================
@Composable
private fun TransferTab(
    hosts: List<DeviceItem>,
    selectedHostId: String,
    onSelectHost: (String) -> Unit,
    status: P2pStatus,
    controllerUrl: String,
    masterToken: String,
    networkConfig: NetworkConfig,
    onEnableFileProxy: (onDone: () -> Unit) -> Unit,
    transfers: List<TransferRecord>,
    onAddTransfer: (TransferRecord) -> Unit,
    onUpdateTransfer: (String, String, String, Int?, String) -> Unit,
    onNotify: (String, Boolean) -> Unit
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val selectableHosts = remember(hosts) {
        val online = hosts.filter { it.online }
        if (online.isNotEmpty()) online else hosts
    }
    val activeHost = selectableHosts.firstOrNull { it.deviceId == selectedHostId } ?: selectableHosts.firstOrNull()
    val isWindowsHost = activeHost?.isWindows ?: true
    val hostDisplayName = activeHost?.name?.ifBlank { activeHost.deviceId } ?: "默认主机"

    var channelMode by remember { mutableStateOf("auto") } // "auto" | "direct" | "proxy"
    val isDirectConnected = activeHost != null && status.isPeerConnected(activeHost.deviceId)
    val hasController = controllerUrl.isNotBlank() && masterToken.isNotBlank()
    val activeChannel = when (channelMode) {
        "direct" -> "direct"
        "proxy" -> if (networkConfig.allowFileProxy && hasController) "proxy" else "proxy_disabled"
        else -> when {
            isDirectConnected -> "direct"
            networkConfig.allowFileProxy && hasController -> "proxy"
            else -> "none"
        }
    }

    var currentPath by remember(activeHost?.deviceId) {
        mutableStateOf(if (isWindowsHost) "C:\\" else "/")
    }
    var entries by remember(activeHost?.deviceId, activeChannel) { mutableStateOf<List<FileEntry>>(emptyList()) }
    var proxyShortcuts by remember(activeHost?.deviceId) { mutableStateOf<List<ShortcutEntry>>(emptyList()) }
    var proxyRoots by remember(activeHost?.deviceId) { mutableStateOf<List<String>>(emptyList()) }
    var browserMessage by remember(activeHost?.deviceId, activeChannel) {
        mutableStateOf("选择常用路径或点击刷新浏览文件")
    }
    var showPullDialog by remember { mutableStateOf(false) }
    var showMkdirDialog by remember { mutableStateOf(false) }
    var pendingDeleteEntry by remember { mutableStateOf<FileEntry?>(null) }

    val quickPaths = remember(isWindowsHost, activeChannel, proxyShortcuts, proxyRoots) {
        if (activeChannel == "proxy" && (proxyShortcuts.isNotEmpty() || proxyRoots.isNotEmpty())) {
            val fromRoots = proxyRoots.map { root ->
                QuickPath(
                    label = if (root == "/") "根目录 (/)" else "盘符 ($root)",
                    subtitle = root,
                    path = root,
                    icon = Icons.Rounded.Storage
                )
            }
            val fromShortcuts = proxyShortcuts.map { sc ->
                val icon = when (sc.kind.lowercase(Locale.US)) {
                    "downloads" -> Icons.Rounded.Download
                    "desktop" -> Icons.Rounded.DesktopWindows
                    "documents" -> Icons.Rounded.Description
                    "pictures" -> Icons.Rounded.Image
                    "tmp" -> Icons.Rounded.FolderOpen
                    else -> Icons.Rounded.Folder
                }
                QuickPath(
                    label = sc.label.ifBlank { sc.path },
                    subtitle = sc.path,
                    path = sc.path,
                    icon = icon
                )
            }
            fromRoots + fromShortcuts
        } else if (isWindowsHost) {
            listOf(
                QuickPath("系统盘 (C:)", "C:\\", "C:\\", Icons.Rounded.Storage),
                QuickPath("固态游戏 (G:)", "G:\\", "G:\\", Icons.Rounded.Storage),
                QuickPath("下载目录", "Downloads", "C:\\Users\\Public\\Downloads", Icons.Rounded.Download),
                QuickPath("桌面", "Desktop", "C:\\Users\\Public\\Desktop", Icons.Rounded.DesktopWindows),
                QuickPath("文档", "Documents", "C:\\Users\\Public\\Documents", Icons.Rounded.Description),
                QuickPath("图片", "Pictures", "C:\\Users\\Public\\Pictures", Icons.Rounded.Image)
            )
        } else {
            listOf(
                QuickPath("根目录 (/)", "Root", "/", Icons.Rounded.Storage),
                QuickPath("临时目录 (/tmp)", "Temp", "/tmp", Icons.Rounded.FolderOpen),
                QuickPath("用户主目录 (/home)", "Home", "/home", Icons.Rounded.Folder),
                QuickPath("系统数据 (/var)", "Var", "/var", Icons.Rounded.Description)
            )
        }
    }

    val loadDir: (String) -> Unit = { path ->
        if (activeChannel == "proxy") {
            val hostId = activeHost?.deviceId.orEmpty()
            if (hostId.isBlank()) {
                browserMessage = "请先选择目标主机"
            } else {
                scope.launch {
                    browserMessage = "通过应急代理读取目录中..."
                    val res = ControllerClient.proxyFsList(controllerUrl, masterToken, hostId, path)
                    res.onSuccess { list ->
                        entries = list.sortedWith(compareByDescending<FileEntry> { it.isDir }.thenBy { it.name.lowercase() })
                        currentPath = path
                        browserMessage = "共 ${list.size} 项（应急代理）"
                    }.onFailure { err ->
                        browserMessage = "读取失败: ${err.message}"
                        onNotify("应急代理读取失败: ${err.message}", true)
                    }
                }
            }
        } else if (activeChannel == "direct") {
            val hostId = activeHost?.deviceId.orEmpty()
            if (hostId.isBlank() || !P2pForegroundService.isEngineActive()) {
                browserMessage = "尚未建立直连隧道"
                onNotify("尚未连接直连隧道", true)
            } else {
                scope.launch {
                    browserMessage = "读取目录中..."
                    val raw = withContext(Dispatchers.IO) {
                        P2pForegroundService.withActiveHandle { h ->
                            P2pNative.nativeFsListPeer(h, hostId, path)
                        }
                    }
                    if (raw == null) {
                        browserMessage = "直连隧道已断开"
                        onNotify("直连隧道已断开", true)
                    } else {
                        runCatching {
                            val list = P2pJsonParser.parseFileList(raw)
                            entries = list.sortedWith(compareByDescending<FileEntry> { it.isDir }.thenBy { it.name.lowercase() })
                            currentPath = path
                            browserMessage = "共 ${list.size} 项"
                        }.onFailure {
                            browserMessage = "读取失败: $raw"
                        }
                    }
                }
            }
        } else {
            browserMessage = "尚未建立直连隧道，可开启应急文件代理"
        }
    }

    val loadProxyShortcuts: () -> Unit = {
        val hostId = activeHost?.deviceId.orEmpty()
        if (activeChannel == "proxy" && hostId.isNotBlank()) {
            scope.launch {
                browserMessage = "正在加载远端快捷路径..."
                val res = ControllerClient.proxyFsShortcuts(controllerUrl, masterToken, hostId)
                res.onSuccess { sc ->
                    proxyRoots = sc.roots
                    proxyShortcuts = sc.shortcuts
                    val initialDir = sc.shortcuts.firstOrNull { it.kind == "downloads" }?.path
                        ?: sc.shortcuts.firstOrNull()?.path
                        ?: sc.roots.firstOrNull()
                        ?: currentPath
                    loadDir(initialDir)
                }.onFailure { err ->
                    browserMessage = "快捷路径加载失败: ${err.message}"
                }
            }
        }
    }

    LaunchedEffect(activeHost?.deviceId, activeChannel, networkConfig.allowFileProxy) {
        if (activeChannel == "proxy" && activeHost != null) {
            loadProxyShortcuts()
        }
    }

    val uploadUri: (Uri) -> Unit = { uri ->
        val hostId = activeHost?.deviceId.orEmpty()
        val fileName = queryDisplayName(context, uri) ?: "upload_${System.currentTimeMillis()}"
        val remoteSep = if (isWindowsHost) "\\" else "/"
        val remotePath = currentPath.trimEnd('/', '\\') + remoteSep + fileName

        if (activeChannel == "proxy") {
            if (hostId.isBlank()) {
                onNotify("请先选择目标主机", true)
            } else {
                scope.launch {
                    val recId = "up-${UUID.randomUUID()}"
                    val totalSize = queryFileSize(context, uri) ?: -1L
                    onAddTransfer(
                        TransferRecord(
                            id = recId,
                            hostId = hostId,
                            hostName = hostDisplayName,
                            fileName = fileName,
                            direction = "up",
                            status = "传输中",
                            detail = "应急代理 · $currentPath",
                            progressPct = 0,
                            speedText = ""
                        )
                    )
                    val res = withContext(Dispatchers.IO) {
                        runCatching {
                            context.contentResolver.openInputStream(uri)?.use { input ->
                                ControllerClient.proxyFsUploadFile(
                                    controllerUrl = controllerUrl,
                                    token = masterToken,
                                    deviceId = hostId,
                                    remotePath = remotePath,
                                    inputStream = input,
                                    totalBytes = totalSize,
                                    onProgress = { done, total, bps ->
                                        val pct = if (total > 0L) ((done * 100L) / total).toInt().coerceIn(0, 100) else null
                                        val spd = formatSpeed(bps)
                                        val detailText = if (total > 0L) {
                                            "${formatBytes(done)} / ${formatBytes(total)}"
                                        } else {
                                            formatBytes(done)
                                        }
                                        scope.launch {
                                            onUpdateTransfer(recId, "传输中", detailText, pct, spd)
                                        }
                                    }
                                ).getOrThrow()
                            } ?: error("无法读取所选文件")
                        }
                    }
                    res.onSuccess { sha ->
                        val note = if (sha.isNotBlank()) "SHA256 ${sha.take(10)}…" else "应急代理完成"
                        onUpdateTransfer(recId, "已完成", note, 100, "")
                        onNotify("已通过应急代理上传 $fileName", false)
                        loadDir(currentPath)
                    }.onFailure { err ->
                        onUpdateTransfer(recId, "失败", err.message ?: "上传失败", null, "")
                        onNotify("应急代理上传失败: ${err.message}", true)
                    }
                }
            }
        } else if (activeChannel == "direct") {
            if (hostId.isBlank() || !P2pForegroundService.isEngineActive()) {
                onNotify("尚未连接直连隧道，无法上传", true)
            } else {
                scope.launch {
                    val recId = "up-${UUID.randomUUID()}"
                    onAddTransfer(
                        TransferRecord(
                            id = recId,
                            hostId = hostId,
                            hostName = hostDisplayName,
                            fileName = fileName,
                            direction = "up",
                            status = "传输中",
                            detail = currentPath
                        )
                    )
                    val cacheFile = File(context.cacheDir, "p2p_up_${UUID.randomUUID()}_$fileName")
                    val result = withContext(Dispatchers.IO) {
                        runCatching {
                            context.contentResolver.openInputStream(uri)?.use { input ->
                                cacheFile.outputStream().use { output -> input.copyTo(output) }
                            } ?: error("无法读取所选文件")
                            val raw = P2pForegroundService.withActiveHandle { h ->
                                P2pNative.nativeFsUploadPeer(h, hostId, cacheFile.absolutePath, remotePath)
                            } ?: error("直连隧道已断开")
                            P2pJsonParser.parseTransfer(raw)
                        }.also {
                            runCatching { cacheFile.delete() }
                        }
                    }
                    result.onSuccess { tr ->
                        if (tr.ok) {
                            onUpdateTransfer(recId, "已完成", "SHA256 ${tr.sha256.take(10)}…", 100, "")
                            onNotify("已上传 $fileName 至 $hostDisplayName", false)
                        } else {
                            val errText = tr.error ?: "code=${tr.errorCode}"
                            onUpdateTransfer(recId, "失败", errText, null, "")
                            onNotify("上传失败 ($errText)", true)
                        }
                    }.onFailure { err ->
                        onUpdateTransfer(recId, "失败", err.message ?: "未知错误", null, "")
                        onNotify("上传失败: ${err.message}", true)
                    }
                }
            }
        } else {
            onNotify("尚未建立直连隧道，请先开启应急文件代理", true)
        }
    }

    val pullRemoteFile: (String) -> Unit = { remotePath ->
        val hostId = activeHost?.deviceId.orEmpty()
        val fileName = remotePath.substringAfterLast('/').substringAfterLast('\\').ifBlank { "download.bin" }

        if (activeChannel == "proxy") {
            if (hostId.isBlank()) {
                onNotify("请先选择目标主机", true)
            } else {
                scope.launch {
                    val recId = "dl-${UUID.randomUUID()}"
                    onAddTransfer(
                        TransferRecord(
                            id = recId,
                            hostId = hostId,
                            hostName = hostDisplayName,
                            fileName = fileName,
                            direction = "down",
                            status = "传输中",
                            detail = "应急代理 · $remotePath",
                            progressPct = 0,
                            speedText = ""
                        )
                    )
                    val tempFile = File(context.cacheDir, "p2p_proxy_dl_${UUID.randomUUID()}_$fileName")
                    val res = withContext(Dispatchers.IO) {
                        runCatching {
                            val bytes = ControllerClient.proxyFsDownloadToFile(
                                controllerUrl = controllerUrl,
                                token = masterToken,
                                deviceId = hostId,
                                remotePath = remotePath,
                                destFile = tempFile,
                                onProgress = { done, total, bps ->
                                    val pct = if (total > 0L) ((done * 100L) / total).toInt().coerceIn(0, 100) else null
                                    val spd = formatSpeed(bps)
                                    val detailText = if (total > 0L) {
                                        "${formatBytes(done)} / ${formatBytes(total)}"
                                    } else {
                                        formatBytes(done)
                                    }
                                    scope.launch {
                                        onUpdateTransfer(recId, "传输中", detailText, pct, spd)
                                    }
                                }
                            ).getOrThrow()
                            val savedLabel = saveFileToDownloads(context, tempFile, fileName)
                            bytes to savedLabel
                        }.also {
                            runCatching { tempFile.delete() }
                        }
                    }
                    res.onSuccess { (bytes, savedLabel) ->
                        onUpdateTransfer(recId, "已完成", "${formatBytes(bytes)} · $savedLabel", 100, "")
                        onNotify("已保存 $fileName 到 $savedLabel", false)
                    }.onFailure { err ->
                        onUpdateTransfer(recId, "失败", err.message ?: "下载失败", null, "")
                        onNotify("应急代理下载失败: ${err.message}", true)
                    }
                }
            }
        } else if (activeChannel == "direct") {
            if (hostId.isBlank() || !P2pForegroundService.isEngineActive()) {
                onNotify("尚未连接直连隧道，无法拉取", true)
            } else {
                scope.launch {
                    val recId = "dl-${UUID.randomUUID()}"
                    onAddTransfer(
                        TransferRecord(
                            id = recId,
                            hostId = hostId,
                            hostName = hostDisplayName,
                            fileName = fileName,
                            direction = "down",
                            status = "传输中",
                            detail = remotePath
                        )
                    )
                    val outDir = File(
                        context.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS) ?: context.filesDir,
                        "P2PRemote"
                    ).apply { mkdirs() }
                    val localFile = File(outDir, fileName)
                    val res = withContext(Dispatchers.IO) {
                        runCatching {
                            val raw = P2pForegroundService.withActiveHandle { h ->
                                P2pNative.nativeFsDownloadPeer(h, hostId, remotePath, localFile.absolutePath)
                            } ?: error("直连隧道已断开")
                            P2pJsonParser.parseTransfer(raw)
                        }
                    }
                    res.onSuccess { tr ->
                        if (tr.ok) {
                            onUpdateTransfer(recId, "已完成", "SHA256 ${tr.sha256.take(10)}…", 100, "")
                            onNotify("已拉取 $fileName 至 Downloads/P2PRemote", false)
                        } else {
                            val errText = tr.error ?: "code=${tr.errorCode}"
                            onUpdateTransfer(recId, "失败", errText, null, "")
                            onNotify("拉取失败 ($errText)", true)
                        }
                    }.onFailure { err ->
                        onUpdateTransfer(recId, "失败", err.message ?: "未知错误", null, "")
                        onNotify("拉取失败: ${err.message}", true)
                    }
                }
            }
        } else {
            onNotify("尚未建立直连隧道，请先开启应急文件代理", true)
        }
    }

    val mediaPicker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        uri?.let(uploadUri)
    }
    val filePicker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        uri?.let(uploadUri)
    }

    Column(modifier = Modifier.fillMaxSize()) {
        // Header
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(start = 18.dp, end = 8.dp, top = 16.dp, bottom = 6.dp),
            verticalAlignment = Alignment.CenterVertically
        ) {
            Column(modifier = Modifier.weight(1f)) {
                Text("文件传输", fontSize = 24.sp, fontWeight = FontWeight.Bold, color = D1InkPrimary)
                Text(
                    text = "隧道: ${status.state} · 当前目标: $hostDisplayName",
                    fontSize = 12.sp,
                    color = D1InkSecondary
                )
            }
            IconButton(
                onClick = {
                    if (activeChannel == "proxy") loadProxyShortcuts() else loadDir(currentPath)
                }
            ) {
                Icon(Icons.Rounded.Refresh, contentDescription = "刷新", tint = D1InkSecondary)
            }
        }

        // 3-pill Channel Switcher: 自动 / 直连 / 应急代理
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 4.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            val modes = listOf(
                "auto" to "自动",
                "direct" to "直连",
                "proxy" to "应急代理"
            )
            modes.forEach { (key, label) ->
                val selected = channelMode == key
                Surface(
                    shape = RoundedCornerShape(999.dp),
                    color = when {
                        selected && key == "proxy" -> D1Amber
                        selected -> D1Cobalt
                        else -> D1Card
                    },
                    border = if (selected) null else BorderStroke(1.dp, D1Border),
                    modifier = Modifier.clickable { channelMode = key }
                ) {
                    Text(
                        text = label,
                        color = if (selected) Color.White else D1InkPrimary,
                        fontSize = 12.sp,
                        fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
                        modifier = Modifier.padding(horizontal = 14.dp, vertical = 6.dp)
                    )
                }
            }
            Spacer(Modifier.weight(1f))
            if (activeChannel == "proxy") {
                Surface(
                    shape = RoundedCornerShape(999.dp),
                    color = D1AmberSoft,
                    border = BorderStroke(1.dp, Color(0xFFFDE68A))
                ) {
                    Text(
                        text = "应急文件代理（经控制中心）",
                        color = D1Amber,
                        fontSize = 10.sp,
                        fontWeight = FontWeight.SemiBold,
                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp)
                    )
                }
            }
        }

        // Multi-host selector pills
        if (selectableHosts.isNotEmpty()) {
            LazyRow(
                contentPadding = PaddingValues(horizontal = 16.dp, vertical = 4.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                items(selectableHosts, key = { it.deviceId }) { host ->
                    val selected = host.deviceId == activeHost?.deviceId
                    Surface(
                        shape = RoundedCornerShape(999.dp),
                        color = if (selected) D1Cobalt else D1Card,
                        border = if (selected) null else BorderStroke(1.dp, D1Border),
                        modifier = Modifier.clickable { onSelectHost(host.deviceId) }
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 7.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp)
                        ) {
                            Box(
                                modifier = Modifier
                                    .size(7.dp)
                                    .clip(CircleShape)
                                    .background(
                                        when {
                                            selected -> Color.White
                                            host.online -> D1Green
                                            else -> D1InkMuted
                                        }
                                    )
                            )
                            Text(
                                text = host.name.ifBlank { host.deviceId },
                                color = if (selected) Color.White else D1InkPrimary,
                                fontSize = 12.sp,
                                fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium
                            )
                        }
                    }
                }
            }
        }

        LazyColumn(
            modifier = Modifier.fillMaxSize(),
            contentPadding = PaddingValues(horizontal = 16.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            if (activeChannel == "none" || activeChannel == "proxy_disabled") {
                item {
                    D1SurfaceCard {
                        Column(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(18.dp),
                            verticalArrangement = Arrangement.spacedBy(10.dp)
                        ) {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp)
                            ) {
                                Surface(
                                    shape = CircleShape,
                                    color = D1AmberSoft,
                                    modifier = Modifier.size(34.dp)
                                ) {
                                    Box(contentAlignment = Alignment.Center) {
                                        Icon(
                                            imageVector = Icons.Rounded.WarningAmber,
                                            contentDescription = null,
                                            tint = D1Amber,
                                            modifier = Modifier.size(18.dp)
                                        )
                                    }
                                }
                                Text(
                                    text = "尚未建立直连隧道",
                                    fontSize = 15.sp,
                                    fontWeight = FontWeight.Bold,
                                    color = D1InkPrimary
                                )
                            }
                            Text(
                                text = "当前未与「$hostDisplayName」建立 P2P 直连隧道。你可以一键开启应急文件代理（经控制中心内存流转发，不落盘，默认关闭），立即浏览与传文件。",
                                fontSize = 12.sp,
                                color = D1InkSecondary,
                                lineHeight = 18.sp
                            )
                            Button(
                                onClick = {
                                    onEnableFileProxy {
                                        loadProxyShortcuts()
                                    }
                                },
                                enabled = hasController,
                                modifier = Modifier.fillMaxWidth(),
                                shape = RoundedCornerShape(12.dp),
                                colors = ButtonDefaults.buttonColors(containerColor = D1Amber)
                            ) {
                                Text("开启应急文件代理", fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
                            }
                        }
                    }
                }
            } else if (activeChannel == "direct" && !isDirectConnected) {
                item {
                    D1SurfaceCard {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(14.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(10.dp)
                        ) {
                            Icon(Icons.Rounded.Lan, contentDescription = null, tint = D1Amber, modifier = Modifier.size(20.dp))
                            Column(modifier = Modifier.weight(1f)) {
                                Text(
                                    text = "直连隧道尚未建立",
                                    fontSize = 13.sp,
                                    fontWeight = FontWeight.SemiBold,
                                    color = D1InkPrimary
                                )
                                Text(
                                    text = "请等待自动打洞完成，或切换至「自动 / 应急代理」通道。",
                                    fontSize = 11.sp,
                                    color = D1InkSecondary
                                )
                            }
                        }
                    }
                }
            }

            // 3 Circular D1 Cobalt Quick Actions
            item {
                D1SurfaceCard {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(vertical = 16.dp, horizontal = 12.dp),
                        horizontalArrangement = Arrangement.SpaceEvenly
                    ) {
                        CircularCobaltAction(
                            icon = Icons.Rounded.PhotoLibrary,
                            label = "传照片视频",
                            onClick = { mediaPicker.launch(arrayOf("image/*", "video/*")) }
                        )
                        CircularCobaltAction(
                            icon = Icons.Rounded.UploadFile,
                            label = "传文件",
                            onClick = { filePicker.launch(arrayOf("*/*")) }
                        )
                        CircularCobaltAction(
                            icon = Icons.Rounded.Download,
                            label = "拉取文件",
                            onClick = { showPullDialog = true }
                        )
                    }
                }
            }

            // 常用路径与盘符 grouped card
            item {
                Text(
                    text = if (activeChannel == "proxy") "远端盘符与快捷路径" else "常用路径与盘符",
                    fontSize = 13.sp,
                    fontWeight = FontWeight.SemiBold,
                    color = D1InkSecondary,
                    modifier = Modifier.padding(horizontal = 4.dp)
                )
            }
            item {
                D1SurfaceCard {
                    Column {
                        quickPaths.forEachIndexed { idx, qp ->
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clickable { loadDir(qp.path) }
                                    .padding(horizontal = 14.dp, vertical = 12.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp)
                            ) {
                                Surface(
                                    shape = RoundedCornerShape(10.dp),
                                    color = D1CobaltSoft,
                                    modifier = Modifier.size(34.dp)
                                ) {
                                    Box(contentAlignment = Alignment.Center) {
                                        Icon(
                                            imageVector = qp.icon,
                                            contentDescription = null,
                                            tint = D1Cobalt,
                                            modifier = Modifier.size(18.dp)
                                        )
                                    }
                                }
                                Column(modifier = Modifier.weight(1f)) {
                                    Text(
                                        text = qp.label,
                                        fontSize = 14.sp,
                                        fontWeight = FontWeight.Medium,
                                        color = D1InkPrimary
                                    )
                                    Text(
                                        text = qp.path,
                                        fontSize = 11.sp,
                                        color = D1InkMuted,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis
                                    )
                                }
                                Icon(
                                    imageVector = Icons.Rounded.ChevronRight,
                                    contentDescription = null,
                                    tint = D1InkMuted
                                )
                            }
                            if (idx < quickPaths.lastIndex) {
                                HorizontalDivider(
                                    color = D1Border,
                                    thickness = 0.5.dp,
                                    modifier = Modifier.padding(start = 60.dp)
                                )
                            }
                        }
                    }
                }
            }

            // Interactive Remote File Browser
            item {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 4.dp),
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    Text(
                        text = "远端目录",
                        fontSize = 13.sp,
                        fontWeight = FontWeight.SemiBold,
                        color = D1InkSecondary,
                        modifier = Modifier.weight(1f)
                    )
                    Text(
                        text = browserMessage,
                        fontSize = 11.sp,
                        color = D1InkMuted,
                        style = TnumStyle
                    )
                }
            }
            item {
                D1SurfaceCard {
                    Column(modifier = Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(4.dp)
                        ) {
                            OutlinedTextField(
                                value = currentPath,
                                onValueChange = { currentPath = it },
                                singleLine = true,
                                modifier = Modifier.weight(1f),
                                textStyle = TextStyle(fontSize = 13.sp, color = D1InkPrimary),
                                colors = OutlinedTextFieldDefaults.colors(
                                    focusedBorderColor = D1Cobalt,
                                    unfocusedBorderColor = D1Border
                                )
                            )
                            IconButton(onClick = { loadDir(parentPath(currentPath, isWindowsHost)) }) {
                                Icon(
                                    imageVector = Icons.Rounded.SubdirectoryArrowLeft,
                                    contentDescription = "上一级",
                                    tint = D1InkSecondary
                                )
                            }
                            if (activeChannel == "proxy") {
                                IconButton(onClick = { showMkdirDialog = true }) {
                                    Icon(
                                        imageVector = Icons.Rounded.CreateNewFolder,
                                        contentDescription = "新建文件夹",
                                        tint = D1Cobalt
                                    )
                                }
                            }
                            Button(
                                onClick = { loadDir(currentPath) },
                                shape = RoundedCornerShape(10.dp),
                                colors = ButtonDefaults.buttonColors(containerColor = D1Cobalt),
                                contentPadding = PaddingValues(horizontal = 12.dp, vertical = 10.dp)
                            ) {
                                Text("打开", fontSize = 12.sp)
                            }
                        }

                        if (entries.isEmpty()) {
                            Text(
                                text = "点击上方快捷盘符或「打开」加载目录内容",
                                fontSize = 12.sp,
                                color = D1InkMuted,
                                modifier = Modifier.padding(vertical = 8.dp)
                            )
                        } else {
                            entries.forEachIndexed { idx, entry ->
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .clip(RoundedCornerShape(10.dp))
                                        .clickable {
                                            if (entry.isDir) {
                                                loadDir(entry.path)
                                            } else {
                                                pullRemoteFile(entry.path)
                                            }
                                        }
                                        .padding(horizontal = 6.dp, vertical = 9.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                                ) {
                                    Icon(
                                        imageVector = if (entry.isDir) Icons.Rounded.Folder else Icons.Rounded.InsertDriveFile,
                                        contentDescription = null,
                                        tint = if (entry.isDir) D1Cobalt else D1InkSecondary,
                                        modifier = Modifier.size(20.dp)
                                    )
                                    Text(
                                        text = entry.name,
                                        fontSize = 13.sp,
                                        color = D1InkPrimary,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                        modifier = Modifier.weight(1f)
                                    )
                                    Text(
                                        text = if (entry.isDir) "目录" else formatBytes(entry.size),
                                        fontSize = 11.sp,
                                        color = D1InkMuted,
                                        style = TnumStyle
                                    )
                                    if (activeChannel == "proxy") {
                                        IconButton(
                                            onClick = { pendingDeleteEntry = entry },
                                            modifier = Modifier.size(28.dp)
                                        ) {
                                            Icon(
                                                imageVector = Icons.Rounded.DeleteOutline,
                                                contentDescription = "删除",
                                                tint = D1InkMuted,
                                                modifier = Modifier.size(16.dp)
                                            )
                                        }
                                    }
                                }
                                if (idx < entries.lastIndex) {
                                    HorizontalDivider(color = D1Border, thickness = 0.5.dp)
                                }
                            }
                        }
                    }
                }
            }

            // Recent transfers tagged by host name with live % & MB/s progress
            item {
                Text(
                    text = "传输中 & 最近接收",
                    fontSize = 13.sp,
                    fontWeight = FontWeight.SemiBold,
                    color = D1InkSecondary,
                    modifier = Modifier.padding(horizontal = 4.dp)
                )
            }
            if (transfers.isEmpty()) {
                item {
                    D1SurfaceCard {
                        Text(
                            text = "暂无传输记录，发送或拉取文件后会在这里显示进度与校验结果。",
                            fontSize = 12.sp,
                            color = D1InkMuted,
                            modifier = Modifier.padding(16.dp)
                        )
                    }
                }
            } else {
                items(transfers, key = { it.id }) { rec ->
                    D1SurfaceCard {
                        Column(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(12.dp),
                            verticalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(10.dp)
                            ) {
                                Surface(
                                    shape = CircleShape,
                                    color = if (rec.direction == "up") D1CobaltSoft else D1GreenSoft,
                                    modifier = Modifier.size(34.dp)
                                ) {
                                    Box(contentAlignment = Alignment.Center) {
                                        Icon(
                                            imageVector = if (rec.direction == "up") Icons.Rounded.ArrowUpward else Icons.Rounded.ArrowDownward,
                                            contentDescription = null,
                                            tint = if (rec.direction == "up") D1Cobalt else D1Green,
                                            modifier = Modifier.size(18.dp)
                                        )
                                    }
                                }
                                Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                    Text(
                                        text = rec.fileName,
                                        fontSize = 13.sp,
                                        fontWeight = FontWeight.Medium,
                                        color = D1InkPrimary,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis
                                    )
                                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                                        Surface(shape = RoundedCornerShape(5.dp), color = Color(0xFFF1F5F9)) {
                                            Text(
                                                text = rec.hostName,
                                                fontSize = 10.sp,
                                                color = D1InkSecondary,
                                                modifier = Modifier.padding(horizontal = 5.dp, vertical = 1.dp)
                                            )
                                        }
                                        Text(
                                            text = rec.detail,
                                            fontSize = 11.sp,
                                            color = D1InkMuted,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                            style = TnumStyle
                                        )
                                    }
                                }
                                Column(horizontalAlignment = Alignment.End) {
                                    Text(
                                        text = if (rec.status == "传输中" && rec.progressPct != null) {
                                            "${rec.progressPct}%"
                                        } else {
                                            rec.status
                                        },
                                        fontSize = 11.sp,
                                        fontWeight = FontWeight.SemiBold,
                                        style = TnumStyle,
                                        color = when (rec.status) {
                                            "已完成" -> D1Green
                                            "失败" -> D1Danger
                                            else -> D1Cobalt
                                        }
                                    )
                                    if (rec.speedText.isNotBlank() && rec.status == "传输中") {
                                        Text(
                                            text = rec.speedText,
                                            fontSize = 10.sp,
                                            color = D1InkMuted,
                                            style = TnumStyle
                                        )
                                    }
                                }
                            }
                            if (rec.status == "传输中" && rec.progressPct != null) {
                                LinearProgressIndicator(
                                    progress = { (rec.progressPct / 100f).coerceIn(0f, 1f) },
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .height(4.dp)
                                        .clip(RoundedCornerShape(999.dp)),
                                    color = D1Cobalt,
                                    trackColor = D1CobaltSoft
                                )
                            }
                        }
                    }
                }
            }
        }
    }

    if (showPullDialog) {
        var remoteInput by remember { mutableStateOf(currentPath) }
        AlertDialog(
            onDismissRequest = { showPullDialog = false },
            containerColor = D1Card,
            title = { Text("拉取远端文件", fontWeight = FontWeight.Bold) },
            text = {
                OutlinedTextField(
                    value = remoteInput,
                    onValueChange = { remoteInput = it },
                    label = { Text("远端文件完整路径") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth()
                )
            },
            confirmButton = {
                Button(
                    onClick = {
                        showPullDialog = false
                        if (remoteInput.isNotBlank()) pullRemoteFile(remoteInput.trim())
                    },
                    colors = ButtonDefaults.buttonColors(containerColor = D1Cobalt)
                ) {
                    Text("开始拉取")
                }
            },
            dismissButton = {
                TextButton(onClick = { showPullDialog = false }) {
                    Text("取消", color = D1InkSecondary)
                }
            }
        )
    }

    if (showMkdirDialog) {
        var folderName by remember { mutableStateOf("") }
        AlertDialog(
            onDismissRequest = { showMkdirDialog = false },
            containerColor = D1Card,
            title = { Text("新建文件夹", fontWeight = FontWeight.Bold) },
            text = {
                OutlinedTextField(
                    value = folderName,
                    onValueChange = { folderName = it },
                    label = { Text("文件夹名称") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth()
                )
            },
            confirmButton = {
                Button(
                    onClick = {
                        val name = folderName.trim()
                        showMkdirDialog = false
                        val hostId = activeHost?.deviceId.orEmpty()
                        if (name.isNotBlank() && hostId.isNotBlank()) {
                            val sep = if (isWindowsHost) "\\" else "/"
                            val fullPath = currentPath.trimEnd('/', '\\') + sep + name
                            scope.launch {
                                ControllerClient.proxyFsMkdir(controllerUrl, masterToken, hostId, fullPath)
                                    .onSuccess {
                                        onNotify("已创建文件夹 $name", false)
                                        loadDir(currentPath)
                                    }
                                    .onFailure { err ->
                                        onNotify("创建失败: ${err.message}", true)
                                    }
                            }
                        }
                    },
                    colors = ButtonDefaults.buttonColors(containerColor = D1Cobalt)
                ) {
                    Text("创建")
                }
            },
            dismissButton = {
                TextButton(onClick = { showMkdirDialog = false }) {
                    Text("取消", color = D1InkSecondary)
                }
            }
        )
    }

    pendingDeleteEntry?.let { entry ->
        AlertDialog(
            onDismissRequest = { pendingDeleteEntry = null },
            containerColor = D1Card,
            title = { Text("确认删除", fontWeight = FontWeight.Bold) },
            text = {
                Text(
                    text = "确定删除远端${if (entry.isDir) "目录" else "文件"}「${entry.name}」吗？",
                    fontSize = 13.sp,
                    color = D1InkSecondary
                )
            },
            confirmButton = {
                Button(
                    onClick = {
                        pendingDeleteEntry = null
                        val hostId = activeHost?.deviceId.orEmpty()
                        if (hostId.isNotBlank()) {
                            scope.launch {
                                ControllerClient.proxyFsDelete(
                                    controllerUrl = controllerUrl,
                                    token = masterToken,
                                    deviceId = hostId,
                                    path = entry.path,
                                    recursive = entry.isDir
                                ).onSuccess {
                                    onNotify("已删除 ${entry.name}", false)
                                    loadDir(currentPath)
                                }.onFailure { err ->
                                    onNotify("删除失败: ${err.message}", true)
                                }
                            }
                        }
                    },
                    colors = ButtonDefaults.buttonColors(containerColor = D1Danger)
                ) {
                    Text("删除")
                }
            },
            dismissButton = {
                TextButton(onClick = { pendingDeleteEntry = null }) {
                    Text("取消", color = D1InkSecondary)
                }
            }
        )
    }
}

@Composable
private fun CircularCobaltAction(
    icon: ImageVector,
    label: String,
    onClick: () -> Unit
) {
    Column(
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(8.dp),
        modifier = Modifier
            .clip(RoundedCornerShape(12.dp))
            .clickable(onClick = onClick)
            .padding(horizontal = 12.dp, vertical = 4.dp)
    ) {
        Surface(
            shape = CircleShape,
            color = D1Cobalt,
            modifier = Modifier.size(52.dp)
        ) {
            Box(contentAlignment = Alignment.Center) {
                Icon(imageVector = icon, contentDescription = label, tint = Color.White, modifier = Modifier.size(24.dp))
            }
        }
        Text(
            text = label,
            fontSize = 12.sp,
            fontWeight = FontWeight.Medium,
            color = D1InkPrimary
        )
    }
}

// ============================================================
// Tab 3 — 我的 (连接与设置)
// ============================================================
@Composable
private fun ProfileTab(
    controllerUrl: String,
    hasToken: Boolean,
    isBoundVerified: Boolean,
    deviceId: String,
    status: P2pStatus,
    links: List<LinkItem>,
    enableVpnMode: Boolean,
    onToggleVpnMode: (Boolean) -> Unit,
    enableFec: Boolean,
    onToggleFec: (Boolean) -> Unit,
    allowFileProxy: Boolean,
    onToggleFileProxy: (Boolean) -> Unit,
    onScanBind: () -> Unit,
    onManualBind: () -> Unit,
    onDisconnectBind: () -> Unit,
    onConnectTunnel: () -> Unit,
    onStopTunnel: () -> Unit,
    onRefreshMetrics: () -> Unit
) {
    val isBound = controllerUrl.isNotBlank() && hasToken
    val activeLink = links.firstOrNull { it.isConnected } ?: links.firstOrNull()
    val peerAddrSnapshot = status.peerAddr
    val pathText = when {
        peerAddrSnapshot != null && peerAddrSnapshot.count { it == ':' } > 1 -> "IPv6 直连"
        peerAddrSnapshot != null -> "IPv4 直连"
        activeLink?.isIpv6 == true -> "IPv6 直连"
        activeLink != null -> "IPv4 直连"
        else -> "-"
    }
    val rttDisplay = status.stats?.rttMs?.let { String.format(Locale.US, "%.1f ms", it) }
        ?: activeLink?.rttMs?.takeIf { it > 0.0 }?.let { String.format(Locale.US, "%.1f ms", it) }
        ?: "-"
    val lossDisplay = activeLink?.lossPct?.let { String.format(Locale.US, "%.2f%%", it) } ?: "0.00%"
    val fecRecovered = status.stats?.udpFecRecovered ?: activeLink?.udpFecRecovered ?: 0L
    val fecSent = status.stats?.udpFecSent ?: activeLink?.udpFecSent ?: 0L

    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(horizontal = 16.dp, vertical = 16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp)
    ) {
        item {
            Text(
                text = "连接与设置",
                fontSize = 24.sp,
                fontWeight = FontWeight.Bold,
                color = D1InkPrimary,
                modifier = Modifier.padding(horizontal = 2.dp, vertical = 2.dp)
            )
        }

        // Controller Connection Card
        item {
            D1SurfaceCard {
                Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp)
                    ) {
                        Surface(
                            shape = RoundedCornerShape(12.dp),
                            color = if (isBoundVerified) D1GreenSoft else Color(0xFFF1F5F9),
                            modifier = Modifier.size(44.dp)
                        ) {
                            Box(contentAlignment = Alignment.Center) {
                                Icon(
                                    imageVector = if (isBoundVerified) Icons.Rounded.Link else Icons.Rounded.LinkOff,
                                    contentDescription = null,
                                    tint = if (isBoundVerified) D1Green else D1InkMuted
                                )
                            }
                        }
                        Column(modifier = Modifier.weight(1f)) {
                            Text(
                                text = when {
                                    isBoundVerified -> "已连接控制中心"
                                    isBound -> "已绑定（待校验）"
                                    else -> "未绑定控制中心"
                                },
                                fontSize = 15.sp,
                                fontWeight = FontWeight.SemiBold,
                                color = D1InkPrimary
                            )
                            Text(
                                text = controllerUrl.ifBlank { "扫码或手动填写控制中心地址与 Token" },
                                fontSize = 12.sp,
                                color = D1InkSecondary,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis
                            )
                        }
                        if (isBoundVerified) {
                            Icon(Icons.Rounded.CheckCircle, contentDescription = null, tint = D1Green, modifier = Modifier.size(20.dp))
                        }
                    }

                    MetricRow("本机设备 ID", deviceId)
                    MetricRow("Master Token", if (hasToken) "已加密保存在本地（绝不记日志）" else "未配置")

                    Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        Button(
                            onClick = onScanBind,
                            modifier = Modifier.weight(1f),
                            shape = RoundedCornerShape(12.dp),
                            colors = ButtonDefaults.buttonColors(containerColor = D1Cobalt)
                        ) {
                            Icon(Icons.Rounded.QrCodeScanner, contentDescription = null, modifier = Modifier.size(16.dp))
                            Spacer(Modifier.width(6.dp))
                            Text("扫码绑定", fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
                        }
                        OutlinedButton(
                            onClick = onManualBind,
                            modifier = Modifier.weight(1f),
                            shape = RoundedCornerShape(12.dp),
                            border = BorderStroke(1.dp, D1Border)
                        ) {
                            Icon(Icons.Rounded.VpnKey, contentDescription = null, modifier = Modifier.size(16.dp), tint = D1InkSecondary)
                            Spacer(Modifier.width(6.dp))
                            Text("手动填写", fontSize = 13.sp, color = D1InkPrimary)
                        }
                    }
                    AnimatedVisibility(visible = isBound) {
                        TextButton(
                            onClick = onDisconnectBind,
                            modifier = Modifier.fillMaxWidth()
                        ) {
                            Text("解除绑定", color = D1Danger, fontSize = 12.sp)
                        }
                    }
                }
            }
        }

        // Connection Mode & FEC Settings
        item {
            D1SurfaceCard {
                Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Text(
                        text = "连接模式",
                        fontSize = 14.sp,
                        fontWeight = FontWeight.SemiBold,
                        color = D1InkPrimary
                    )
                    Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth()) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text(
                                text = if (enableVpnMode) "可选虚拟网卡 VPN 模式" else "免 VPN 端口转发（默认）",
                                fontSize = 14.sp,
                                fontWeight = FontWeight.Medium,
                                color = D1InkPrimary
                            )
                            Text(
                                text = if (enableVpnMode) {
                                    "已启用 P2pVpnService 虚拟网卡（会占用 VPN 槽位）"
                                } else {
                                    "默认开启，可与代理/梯子共存，不占用 VPN 槽位"
                                },
                                fontSize = 12.sp,
                                color = D1InkSecondary
                            )
                        }
                        Spacer(Modifier.width(8.dp))
                        Switch(
                            checked = enableVpnMode,
                            onCheckedChange = onToggleVpnMode,
                            colors = SwitchDefaults.colors(
                                checkedThumbColor = Color.White,
                                checkedTrackColor = D1Cobalt,
                                uncheckedThumbColor = Color.White,
                                uncheckedTrackColor = Color(0xFFCBD5E1)
                            )
                        )
                    }
                    HorizontalDivider(color = D1Border, thickness = 0.5.dp)
                    Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth()) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text(
                                text = "UDP XOR FEC (k=4)",
                                fontSize = 14.sp,
                                fontWeight = FontWeight.Medium,
                                color = D1InkPrimary
                            )
                            Text(
                                text = "弱网串流自动前向纠错，降低花屏与卡顿",
                                fontSize = 12.sp,
                                color = D1InkSecondary
                            )
                        }
                        Spacer(Modifier.width(8.dp))
                        Switch(
                            checked = enableFec,
                            onCheckedChange = onToggleFec,
                            colors = SwitchDefaults.colors(
                                checkedThumbColor = Color.White,
                                checkedTrackColor = D1Cobalt,
                                uncheckedThumbColor = Color.White,
                                uncheckedTrackColor = Color(0xFFCBD5E1)
                            )
                        )
                    }
                    HorizontalDivider(color = D1Border, thickness = 0.5.dp)
                    Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth()) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text(
                                text = "应急文件代理（经控制中心）",
                                fontSize = 14.sp,
                                fontWeight = FontWeight.Medium,
                                color = D1InkPrimary
                            )
                            Text(
                                text = "默认关闭。开启后仅用于直连未通时的应急文件浏览与传输（内存流不落盘，音视频仍禁止中继）",
                                fontSize = 12.sp,
                                color = D1InkSecondary
                            )
                        }
                        Spacer(Modifier.width(8.dp))
                        Switch(
                            checked = allowFileProxy,
                            onCheckedChange = onToggleFileProxy,
                            colors = SwitchDefaults.colors(
                                checkedThumbColor = Color.White,
                                checkedTrackColor = D1Amber,
                                uncheckedThumbColor = Color.White,
                                uncheckedTrackColor = Color(0xFFCBD5E1)
                            )
                        )
                    }
                }
            }
        }

        // Live Direct-Link Metrics Card
        item {
            D1SurfaceCard {
                Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Icon(Icons.Rounded.Speed, contentDescription = null, tint = D1Cobalt, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.width(6.dp))
                        Text(
                            text = "实时直连指标",
                            fontSize = 14.sp,
                            fontWeight = FontWeight.SemiBold,
                            color = D1InkPrimary,
                            modifier = Modifier.weight(1f)
                        )
                        Text(
                            text = status.state,
                            fontSize = 12.sp,
                            fontWeight = FontWeight.SemiBold,
                            color = if (status.state == "connected") D1Green else D1InkMuted
                        )
                    }

                    // Highlight KPI row
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        MetricTile("路径", pathText, Modifier.weight(1f))
                        MetricTile("RTT", rttDisplay, Modifier.weight(1f))
                        MetricTile("丢包", lossDisplay, Modifier.weight(1f))
                    }
                    MetricRow("信令通道", if (status.controllerConnected) "已连接" else "未连接")
                    MetricRow(
                        "已直连对端",
                        if (status.connectedPeers.isEmpty()) "暂无" else status.connectedPeers.joinToString(", ")
                    )
                    MetricRow("FEC 纠错", "k=${if (enableFec) 4 else 0} · 已发 $fecSent / 恢复 $fecRecovered")
                    MetricRow("重传次数", "${status.stats?.retransmits ?: activeLink?.retransmits ?: 0}")
                    MetricRow("远端直连", status.peerAddr ?: activeLink?.peerEndpoint ?: "-")
                    MetricRow("本地端点", status.localAddr ?: "-")
                    MetricRow("内核版本", status.version.ifBlank { "-" })
                    status.lastError?.let { err ->
                        Text("错误: $err", color = D1Danger, fontSize = 12.sp)
                    }

                    Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        Button(
                            onClick = if (status.state == "connected") onStopTunnel else onConnectTunnel,
                            modifier = Modifier.weight(1f),
                            shape = RoundedCornerShape(12.dp),
                            colors = ButtonDefaults.buttonColors(
                                containerColor = if (status.state == "connected") D1Danger else D1Cobalt
                            )
                        ) {
                            Text(if (status.state == "connected") "断开隧道" else "启动隧道", fontSize = 13.sp)
                        }
                        OutlinedButton(
                            onClick = onRefreshMetrics,
                            modifier = Modifier.weight(1f),
                            shape = RoundedCornerShape(12.dp),
                            border = BorderStroke(1.dp, D1Border)
                        ) {
                            Icon(Icons.Rounded.Refresh, contentDescription = null, modifier = Modifier.size(16.dp), tint = D1InkSecondary)
                            Spacer(Modifier.width(4.dp))
                            Text("刷新指标", fontSize = 13.sp, color = D1InkPrimary)
                        }
                    }
                }
            }
        }

        // Zero-Relay Security Footer
        item {
            Surface(
                shape = RoundedCornerShape(14.dp),
                color = D1GreenSoft,
                border = BorderStroke(1.dp, Color(0xFFBBF7D0)),
                modifier = Modifier.fillMaxWidth()
            ) {
                Row(
                    modifier = Modifier.padding(14.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp)
                ) {
                    Icon(Icons.Rounded.VerifiedUser, contentDescription = null, tint = D1Green, modifier = Modifier.size(20.dp))
                    Column {
                        Text(
                            text = "Zero-Relay P2P 端到端加密",
                            fontSize = 13.sp,
                            fontWeight = FontWeight.SemiBold,
                            color = D1Green
                        )
                        Text(
                            text = "控制中心仅传递信令与元数据，绝不中继音视频或文件流量。",
                            fontSize = 11.sp,
                            color = Color(0xFF15803D)
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun MoonlightAddressDialog(
    hostName: String,
    isDirectConnected: Boolean,
    sunshineReachable: Boolean?,
    onCopyAddress: () -> Unit,
    onOpenMoonlight: () -> Unit,
    onDismiss: () -> Unit
) {
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = D1Card,
        title = {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Icon(Icons.Rounded.PlayArrow, contentDescription = null, tint = D1Cobalt)
                Text("连接地址 · $hostName", fontSize = 16.sp, fontWeight = FontWeight.Bold)
            }
        },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Surface(
                    shape = RoundedCornerShape(12.dp),
                    color = D1CobaltSoft,
                    border = BorderStroke(1.dp, Color(0xFFBFDBFE)),
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Column(
                        modifier = Modifier.padding(14.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(4.dp)
                    ) {
                        Text("在 Moonlight 手动添加地址", fontSize = 11.sp, color = D1Cobalt)
                        Text(
                            text = "127.0.0.1",
                            fontSize = 26.sp,
                            fontWeight = FontWeight.Bold,
                            fontFamily = FontFamily.Monospace,
                            color = D1InkPrimary,
                            style = TnumStyle
                        )
                    }
                }
                Text(
                    text = when {
                        isDirectConnected && sunshineReachable == true -> "✓ 已检测到 Sunshine（127.0.0.1:47989 可达），可直接添加并配对。"
                        isDirectConnected -> "直连隧道已建立，正在等待或探测 127.0.0.1:47989。"
                        else -> "正在自动打洞建立直连隧道，你可以先复制 127.0.0.1 并打开 Moonlight。"
                    },
                    fontSize = 12.sp,
                    color = if (isDirectConnected && sunshineReachable == true) D1Green else D1InkSecondary
                )
                Text(
                    text = "提示：在 Moonlight 点右上角「+」手动输入 127.0.0.1（自动发现不支持本机回环地址），首次配对需在电脑 Sunshine 输入 4 位 PIN。",
                    fontSize = 11.sp,
                    color = D1InkMuted,
                    lineHeight = 16.sp
                )
            }
        },
        confirmButton = {
            Button(
                onClick = onOpenMoonlight,
                colors = ButtonDefaults.buttonColors(containerColor = D1Cobalt)
            ) {
                Text("立即打开 Moonlight")
            }
        },
        dismissButton = {
            Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                TextButton(onClick = onCopyAddress) {
                    Text("复制地址", color = D1Cobalt, fontWeight = FontWeight.SemiBold)
                }
                TextButton(onClick = onDismiss) {
                    Text("关闭", color = D1InkSecondary)
                }
            }
        }
    )
}

@Composable
private fun ManualBindDialog(
    initialControllerUrl: String,
    initialToken: String,
    initialPeerAddr: String,
    initialPskB64: String,
    onDismiss: () -> Unit,
    onSave: (String, String, String, String) -> Unit
) {
    var url by remember { mutableStateOf(initialControllerUrl) }
    var token by remember { mutableStateOf(initialToken) }
    var peer by remember { mutableStateOf(initialPeerAddr) }
    var psk by remember { mutableStateOf(initialPskB64) }
    var showAdvanced by remember { mutableStateOf(false) }

    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = D1Card,
        title = {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Icon(Icons.Rounded.Shield, contentDescription = null, tint = D1Cobalt)
                Text("手动填写控制中心 / Token", fontSize = 16.sp, fontWeight = FontWeight.Bold)
            }
        },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                OutlinedTextField(
                    value = url,
                    onValueChange = { url = it },
                    label = { Text("控制中心地址 (https://...)") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth()
                )
                OutlinedTextField(
                    value = token,
                    onValueChange = { token = it },
                    label = { Text("Master Token") },
                    visualTransformation = PasswordVisualTransformation(),
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth()
                )
                TextButton(
                    onClick = { showAdvanced = !showAdvanced },
                    contentPadding = PaddingValues(0.dp)
                ) {
                    Text(
                        text = if (showAdvanced) "隐藏直连调试参数" else "展开直连调试参数 (可选)",
                        fontSize = 12.sp,
                        color = D1Cobalt
                    )
                }
                AnimatedVisibility(visible = showAdvanced) {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        OutlinedTextField(
                            value = peer,
                            onValueChange = { peer = it },
                            label = { Text("直连地址 (ip:port)") },
                            singleLine = true,
                            modifier = Modifier.fillMaxWidth()
                        )
                        OutlinedTextField(
                            value = psk,
                            onValueChange = { psk = it },
                            label = { Text("预共享密钥 PSK (Base64)") },
                            visualTransformation = PasswordVisualTransformation(),
                            singleLine = true,
                            modifier = Modifier.fillMaxWidth()
                        )
                    }
                }
            }
        },
        confirmButton = {
            Button(
                onClick = { onSave(url, token, peer, psk) },
                colors = ButtonDefaults.buttonColors(containerColor = D1Cobalt)
            ) {
                Text("验证并保存")
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text("取消", color = D1InkSecondary)
            }
        }
    )
}

// ============================================================
// Reusable D1 Primitives & Helpers
// ============================================================
@Composable
private fun D1SurfaceCard(
    modifier: Modifier = Modifier,
    content: @Composable () -> Unit
) {
    Surface(
        modifier = modifier.border(0.75.dp, D1Border, RoundedCornerShape(16.dp)),
        shape = RoundedCornerShape(16.dp),
        color = D1Card,
        shadowElevation = 1.dp,
        tonalElevation = 0.dp,
        content = content
    )
}

@Composable
private fun MetricTile(label: String, value: String, modifier: Modifier = Modifier) {
    Surface(
        modifier = modifier,
        shape = RoundedCornerShape(12.dp),
        color = D1Canvas,
        border = BorderStroke(0.5.dp, D1Border)
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(2.dp)
        ) {
            Text(text = label, fontSize = 11.sp, color = D1InkMuted)
            Text(
                text = value,
                fontSize = 13.sp,
                fontWeight = FontWeight.SemiBold,
                color = D1InkPrimary,
                style = TnumStyle,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis
            )
        }
    }
}

@Composable
private fun MetricRow(label: String, value: String) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically
    ) {
        Text(text = label, fontSize = 12.sp, color = D1InkSecondary)
        Spacer(Modifier.width(12.dp))
        Text(
            text = value,
            fontSize = 12.sp,
            fontWeight = FontWeight.Medium,
            color = D1InkPrimary,
            style = TnumStyle,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis
        )
    }
}

private fun osIcon(os: String): ImageVector {
    return when (os.lowercase(Locale.US)) {
        "windows" -> Icons.Rounded.DesktopWindows
        "linux" -> Icons.Rounded.Terminal
        "macos" -> Icons.Rounded.LaptopMac
        else -> Icons.Rounded.Computer
    }
}

private fun findLinkForDevice(links: List<LinkItem>, deviceId: String): LinkItem? {
    return links.firstOrNull { it.toDeviceId == deviceId || it.fromDeviceId == deviceId }
}

private fun parentPath(path: String, isWindows: Boolean): String {
    val clean = path.trimEnd('/', '\\')
    if (isWindows) {
        if (clean.length <= 2 && clean.endsWith(":")) return "$clean\\"
        val idx = maxOf(clean.lastIndexOf('\\'), clean.lastIndexOf('/'))
        if (idx <= 2) {
            return if (clean.length >= 2 && clean[1] == ':') "${clean.substring(0, 2)}\\" else "C:\\"
        }
        return clean.substring(0, idx)
    } else {
        val idx = clean.lastIndexOf('/')
        return if (idx <= 0) "/" else clean.substring(0, idx)
    }
}

private fun formatBytes(bytes: Long): String {
    return when {
        bytes < 1024L -> "$bytes B"
        bytes < 1024L * 1024L -> String.format(Locale.US, "%.1f KB", bytes / 1024.0)
        bytes < 1024L * 1024L * 1024L -> String.format(Locale.US, "%.1f MB", bytes / (1024.0 * 1024.0))
        else -> String.format(Locale.US, "%.2f GB", bytes / (1024.0 * 1024.0 * 1024.0))
    }
}

private fun formatSpeed(bytesPerSec: Double): String {
    if (!bytesPerSec.isFinite() || bytesPerSec <= 0.0) return ""
    return when {
        bytesPerSec < 1024.0 -> String.format(Locale.US, "%.0f B/s", bytesPerSec)
        bytesPerSec < 1024.0 * 1024.0 -> String.format(Locale.US, "%.1f KB/s", bytesPerSec / 1024.0)
        else -> String.format(Locale.US, "%.2f MB/s", bytesPerSec / (1024.0 * 1024.0))
    }
}

private fun saveFileToDownloads(context: Context, sourceFile: File, fileName: String): String {
    val safeName = fileName.replace('/', '_').replace('\\', '_').ifBlank { "download.bin" }
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
        val resolver = context.contentResolver
        val values = ContentValues().apply {
            put(MediaStore.MediaColumns.DISPLAY_NAME, safeName)
            put(MediaStore.MediaColumns.MIME_TYPE, "application/octet-stream")
            put(MediaStore.MediaColumns.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS + "/P2PRemote")
            put(MediaStore.MediaColumns.IS_PENDING, 1)
        }
        val uri = runCatching { resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values) }.getOrNull()
        if (uri != null) {
            val copied = runCatching {
                resolver.openOutputStream(uri)?.use { out ->
                    sourceFile.inputStream().use { input -> input.copyTo(out) }
                } ?: error("无法打开下载输出流")
                values.clear()
                values.put(MediaStore.MediaColumns.IS_PENDING, 0)
                resolver.update(uri, values, null, null)
            }.isSuccess
            if (copied) {
                return "Downloads/P2PRemote/"
            }
            runCatching { resolver.delete(uri, null, null) }
        }
    }
    val fallbackDir = File(
        context.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS) ?: context.filesDir,
        "P2PRemote"
    ).apply { mkdirs() }
    val dest = File(fallbackDir, safeName)
    sourceFile.inputStream().use { input ->
        dest.outputStream().use { output -> input.copyTo(output) }
    }
    return "Downloads/P2PRemote/"
}

private fun queryDisplayName(context: Context, uri: Uri): String? {
    return runCatching {
        context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { cursor ->
            if (cursor.moveToFirst()) cursor.getString(0) else null
        }
    }.getOrNull()
}

private fun queryFileSize(context: Context, uri: Uri): Long? {
    return runCatching {
        context.contentResolver.query(uri, arrayOf(OpenableColumns.SIZE), null, null, null)?.use { cursor ->
            if (cursor.moveToFirst() && !cursor.isNull(0)) cursor.getLong(0) else null
        }
    }.getOrNull()
}
