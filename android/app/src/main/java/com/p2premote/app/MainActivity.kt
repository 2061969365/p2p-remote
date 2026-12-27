package com.p2premote.app

import android.content.Intent
import android.net.VpnService
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Devices
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.Hub
import androidx.compose.material.icons.filled.PowerSettingsNew
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationBarItemDefaults
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp

private val Emerald = Color(0xFF0D8A6A)
private val DeepSlate = Color(0xFF0F1D28)
private val CardSlate = Color(0xFF172836)
private val MutedText = Color(0xFF9BB0BF)

private val AppColorScheme = darkColorScheme(
    primary = Emerald,
    onPrimary = Color.White,
    background = DeepSlate,
    onBackground = Color.White,
    surface = CardSlate,
    onSurface = Color.White,
    secondary = Emerald
)

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContent {
            MaterialTheme(colorScheme = AppColorScheme) {
                P2pRemoteApp()
            }
        }
    }
}

@Composable
private fun P2pRemoteApp() {
    val context = LocalContext.current
    val status by P2pForegroundService.statusFlow.collectAsState()
    var selectedTab by remember { mutableIntStateOf(0) }

    var peerAddr by remember { mutableStateOf("") }
    var pskB64 by remember { mutableStateOf("") }
    var signalingUrl by remember { mutableStateOf("") }
    var masterToken by remember { mutableStateOf("") }
    var enableVpnMode by remember { mutableStateOf(false) }
    var enableFec by remember { mutableStateOf(true) }
    var mappings by remember { mutableStateOf(P2pPresets.sunshineMoonlight()) }

    val startService = {
        val cfg = P2pConfig(
            pskB64 = pskB64.trim(),
            peerAddr = peerAddr.trim(),
            signalingUrl = signalingUrl.trim(),
            masterToken = masterToken.trim(),
            forwards = mappings.map { it.toForwardSpec() },
            udpFecK = if (enableFec) 4 else 0,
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
        if (enableVpnMode && VpnService.prepare(context) == null) {
            context.startService(
                Intent(context, P2pVpnService::class.java).apply {
                    action = P2pVpnService.ACTION_START_VPN
                }
            )
        }
    }

    val stopService = {
        context.startService(
            Intent(context, P2pForegroundService::class.java).apply {
                action = P2pForegroundService.ACTION_STOP
            }
        )
        if (enableVpnMode) {
            context.startService(
                Intent(context, P2pVpnService::class.java).apply {
                    action = P2pVpnService.ACTION_STOP_VPN
                }
            )
        }
    }

    Scaffold(
        containerColor = DeepSlate,
        bottomBar = {
            NavigationBar(containerColor = CardSlate) {
                val tabs = listOf(
                    "设备" to Icons.Default.Devices,
                    "组网与映射" to Icons.Default.Hub,
                    "文件" to Icons.Default.Folder,
                    "状态与绑定" to Icons.Default.Settings
                )
                tabs.forEachIndexed { idx, (label, icon) ->
                    NavigationBarItem(
                        selected = selectedTab == idx,
                        onClick = { selectedTab = idx },
                        icon = { Icon(icon, contentDescription = label) },
                        label = { Text(label) },
                        colors = NavigationBarItemDefaults.colors(
                            selectedIconColor = Color.White,
                            selectedTextColor = Emerald,
                            indicatorColor = Emerald,
                            unselectedIconColor = MutedText,
                            unselectedTextColor = MutedText
                        )
                    )
                }
            }
        }
    ) { padding ->
        Box(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
                .background(DeepSlate)
                .padding(16.dp)
        ) {
            when (selectedTab) {
                0 -> DevicesTab(
                    status = status,
                    peerAddr = peerAddr,
                    onConnect = startService,
                    onDisconnect = stopService,
                    onOpenFiles = { selectedTab = 2 }
                )
                1 -> MeshAndMappingsTab(
                    mappings = mappings,
                    onMappingsChanged = { mappings = it },
                    enableVpnMode = enableVpnMode,
                    onToggleVpnMode = { enableVpnMode = it },
                    enableFec = enableFec,
                    onToggleFec = { enableFec = it }
                )
                2 -> FilesTab(status = status)
                else -> StatusAndBindingTab(
                    status = status,
                    peerAddr = peerAddr,
                    onPeerAddrChange = { peerAddr = it },
                    pskB64 = pskB64,
                    onPskChange = { pskB64 = it },
                    signalingUrl = signalingUrl,
                    onSignalingUrlChange = { signalingUrl = it },
                    masterToken = masterToken,
                    onMasterTokenChange = { masterToken = it }
                )
            }
        }
    }
}

@Composable
private fun DevicesTab(
    status: P2pStatus,
    peerAddr: String,
    onConnect: () -> Unit,
    onDisconnect: () -> Unit,
    onOpenFiles: () -> Unit
) {
    val context = LocalContext.current
    var pendingPowerAction by remember { mutableStateOf<String?>(null) }
    var powerFeedback by remember { mutableStateOf<String?>(null) }

    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text("我的设备", style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold)

        Card(
            colors = CardDefaults.cardColors(containerColor = CardSlate),
            shape = RoundedCornerShape(16.dp),
            modifier = Modifier.fillMaxWidth()
        ) {
            Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("主力主机", style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
                Text(
                    text = if (peerAddr.isBlank()) "未填写直连地址（请在状态与绑定中配置）" else peerAddr,
                    color = MutedText,
                    style = MaterialTheme.typography.bodySmall
                )
                Text(
                    text = "状态: ${status.state} · 中继: 禁用 (Zero-Relay)",
                    color = if (status.state == "connected") Emerald else MutedText,
                    style = MaterialTheme.typography.bodySmall
                )
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Button(
                        onClick = if (status.state == "connected") onDisconnect else onConnect,
                        colors = ButtonDefaults.buttonColors(containerColor = Emerald),
                        modifier = Modifier.weight(1f)
                    ) {
                        Text(if (status.state == "connected") "断开连接" else "一键连接")
                    }
                    OutlinedButton(
                        onClick = {
                            val launch = context.packageManager.getLaunchIntentForPackage("com.limelight")
                            if (launch != null) {
                                context.startActivity(launch)
                            } else {
                                powerFeedback = "未检测到 Moonlight (com.limelight)"
                            }
                        },
                        modifier = Modifier.weight(1f)
                    ) {
                        Text("启动 Moonlight")
                    }
                }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedButton(onClick = onOpenFiles, modifier = Modifier.weight(1f)) {
                        Icon(Icons.Default.Folder, contentDescription = null)
                        Spacer(Modifier.width(6.dp))
                        Text("文件")
                    }
                    OutlinedButton(
                        onClick = { pendingPowerAction = "reboot" },
                        modifier = Modifier.weight(1f)
                    ) {
                        Icon(Icons.Default.Refresh, contentDescription = null)
                        Spacer(Modifier.width(6.dp))
                        Text("重启")
                    }
                    OutlinedButton(
                        onClick = { pendingPowerAction = "shutdown" },
                        modifier = Modifier.weight(1f)
                    ) {
                        Icon(Icons.Default.PowerSettingsNew, contentDescription = null)
                        Spacer(Modifier.width(6.dp))
                        Text("关机")
                    }
                }
                powerFeedback?.let {
                    Text(it, color = Emerald, style = MaterialTheme.typography.bodySmall)
                }
            }
        }
    }

    pendingPowerAction?.let { action ->
        val label = if (action == "reboot") "重启" else "关机"
        AlertDialog(
            onDismissRequest = { pendingPowerAction = null },
            title = { Text("确认远程$label") },
            text = { Text("确定向远端主机发送 5 秒延迟$label 指令吗？此操作需要二次确认。") },
            confirmButton = {
                Button(
                    onClick = {
                        val h = P2pForegroundService.activeHandle
                        if (h != 0L) {
                            val raw = P2pNative.nativePowerAction(h, action, 5, "ok")
                            powerFeedback = "电源指令回执: $raw"
                        } else {
                            powerFeedback = "尚未建立加密隧道"
                        }
                        pendingPowerAction = null
                    },
                    colors = ButtonDefaults.buttonColors(containerColor = Emerald)
                ) {
                    Text("确认$label")
                }
            },
            dismissButton = {
                TextButton(onClick = { pendingPowerAction = null }) {
                    Text("取消")
                }
            }
        )
    }
}

@Composable
private fun MeshAndMappingsTab(
    mappings: List<PortMapping>,
    onMappingsChanged: (List<PortMapping>) -> Unit,
    enableVpnMode: Boolean,
    onToggleVpnMode: (Boolean) -> Unit,
    enableFec: Boolean,
    onToggleFec: (Boolean) -> Unit
) {
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text("组网与映射", style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold)

        Card(colors = CardDefaults.cardColors(containerColor = CardSlate), modifier = Modifier.fillMaxWidth()) {
            Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth()) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text("虚拟网卡 / VPN 模式（可选）", fontWeight = FontWeight.SemiBold)
                        Text("默认关闭，不占用 VPN 槽位，不影响代理应用", color = MutedText, style = MaterialTheme.typography.bodySmall)
                    }
                    Switch(
                        checked = enableVpnMode,
                        onCheckedChange = onToggleVpnMode,
                        colors = SwitchDefaults.colors(checkedTrackColor = Emerald)
                    )
                }
                Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth()) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text("UDP XOR FEC 抗丢包 (k=4)", fontWeight = FontWeight.SemiBold)
                        Text("降低弱网串流画面花屏和重传", color = MutedText, style = MaterialTheme.typography.bodySmall)
                    }
                    Switch(
                        checked = enableFec,
                        onCheckedChange = onToggleFec,
                        colors = SwitchDefaults.colors(checkedTrackColor = Emerald)
                    )
                }
            }
        }

        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            OutlinedButton(onClick = { onMappingsChanged(P2pPresets.sunshineMoonlight()) }) { Text("Sunshine") }
            OutlinedButton(onClick = { onMappingsChanged(P2pPresets.rdpPreset()) }) { Text("RDP") }
            OutlinedButton(onClick = { onMappingsChanged(P2pPresets.sshPreset()) }) { Text("SSH") }
        }

        LazyColumn(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            items(mappings) { m ->
                Card(colors = CardDefaults.cardColors(containerColor = CardSlate), modifier = Modifier.fillMaxWidth()) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(12.dp),
                        horizontalArrangement = Arrangement.SpaceBetween
                    ) {
                        Text(m.label.ifBlank { m.toForwardSpec() }, fontWeight = FontWeight.Medium)
                        Text(m.toForwardSpec(), color = MutedText, style = MaterialTheme.typography.bodySmall)
                    }
                }
            }
        }
    }
}

@Composable
private fun FilesTab(status: P2pStatus) {
    var currentPath by remember { mutableStateOf("") }
    var entries by remember { mutableStateOf<List<FileEntry>>(emptyList()) }
    var infoText by remember { mutableStateOf("点击刷新浏览远端目录") }

    val loadDir: (String) -> Unit = { path ->
        val h = P2pForegroundService.activeHandle
        if (h == 0L) {
            infoText = "请先连接加密隧道"
        } else {
            val raw = P2pNative.nativeFsList(h, path)
            runCatching {
                entries = P2pJsonParser.parseFileList(raw)
                currentPath = path
                infoText = "共 ${entries.size} 项"
            }.onFailure {
                infoText = "读取失败: $raw"
            }
        }
    }

    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Text("远程文件", style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            OutlinedTextField(
                value = currentPath,
                onValueChange = { currentPath = it },
                label = { Text("路径 (留空显示根目录)") },
                modifier = Modifier.weight(1f),
                singleLine = true
            )
            Button(
                onClick = { loadDir(currentPath) },
                colors = ButtonDefaults.buttonColors(containerColor = Emerald)
            ) {
                Text("刷新")
            }
        }
        Text(
            text = "连接状态: ${status.state} · $infoText",
            color = MutedText,
            style = MaterialTheme.typography.bodySmall
        )
        LazyColumn(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            items(entries) { entry ->
                Card(
                    colors = CardDefaults.cardColors(containerColor = CardSlate),
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable { if (entry.isDir) loadDir(entry.path) }
                ) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(12.dp),
                        horizontalArrangement = Arrangement.SpaceBetween
                    ) {
                        Text(if (entry.isDir) "[DIR] ${entry.name}" else entry.name)
                        Text("${entry.size} B", color = MutedText, style = MaterialTheme.typography.bodySmall)
                    }
                }
            }
        }
    }
}

@Composable
private fun StatusAndBindingTab(
    status: P2pStatus,
    peerAddr: String,
    onPeerAddrChange: (String) -> Unit,
    pskB64: String,
    onPskChange: (String) -> Unit,
    signalingUrl: String,
    onSignalingUrlChange: (String) -> Unit,
    masterToken: String,
    onMasterTokenChange: (String) -> Unit
) {
    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Text("状态与绑定", style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold)

        Card(colors = CardDefaults.cardColors(containerColor = CardSlate), modifier = Modifier.fillMaxWidth()) {
            Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text("内核版本: ${status.version.ifBlank { "-" }}")
                Text("连接状态: ${status.state}", color = if (status.state == "connected") Emerald else MutedText)
                Text("RTT: ${status.stats?.rttMs?.let { "%.1f ms".format(it) } ?: "-"}")
                Text("重传次数: ${status.stats?.retransmits ?: 0}")
                Text("FEC: k=${status.udpFecK} · 已发=${status.stats?.udpFecSent ?: 0} · 恢复=${status.stats?.udpFecRecovered ?: 0}")
                Text("IPv6/直连: ${status.peerAddr ?: "-"} · 本地=${status.localAddr ?: "-"}")
                status.lastError?.let { Text("错误: $it", color = Color(0xFFFF8A80)) }
            }
        }

        OutlinedTextField(
            value = peerAddr,
            onValueChange = onPeerAddrChange,
            label = { Text("直连地址 (IPv6/IPv4 ip:port)") },
            modifier = Modifier.fillMaxWidth(),
            singleLine = true
        )
        OutlinedTextField(
            value = pskB64,
            onValueChange = onPskChange,
            label = { Text("预共享密钥 PSK (Base64)") },
            visualTransformation = PasswordVisualTransformation(),
            modifier = Modifier.fillMaxWidth(),
            singleLine = true
        )
        OutlinedTextField(
            value = signalingUrl,
            onValueChange = onSignalingUrlChange,
            label = { Text("信令服务地址 (可选)") },
            modifier = Modifier.fillMaxWidth(),
            singleLine = true
        )
        OutlinedTextField(
            value = masterToken,
            onValueChange = onMasterTokenChange,
            label = { Text("Master Token (本地保密，绝不记录日志)") },
            visualTransformation = PasswordVisualTransformation(),
            modifier = Modifier.fillMaxWidth(),
            singleLine = true
        )
        Spacer(Modifier.height(4.dp))
        Button(
            onClick = { P2pForegroundService.refreshStatus() },
            colors = ButtonDefaults.buttonColors(containerColor = Emerald),
            modifier = Modifier.fillMaxWidth()
        ) {
            Text("刷新实时指标")
        }
    }
}
