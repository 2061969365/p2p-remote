package com.p2premote.app

import android.Manifest
import android.app.Activity
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.net.VpnService
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.displayCutoutPadding
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items as gridItems
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.outlined.Devices
import androidx.compose.material.icons.outlined.Person
import androidx.compose.material.icons.outlined.SwapVert
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.ArrowDownward
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.ChevronLeft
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
import androidx.compose.material.icons.rounded.Fullscreen
import androidx.compose.material.icons.rounded.FullscreenExit
import androidx.compose.material.icons.rounded.GridView
import androidx.compose.material.icons.rounded.Home
import androidx.compose.material.icons.rounded.Image
import androidx.compose.material.icons.rounded.InsertDriveFile
import androidx.compose.material.icons.rounded.Lan
import androidx.compose.material.icons.rounded.LaptopMac
import androidx.compose.material.icons.rounded.Link
import androidx.compose.material.icons.rounded.LinkOff
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material.icons.rounded.MoreVert
import androidx.compose.material.icons.rounded.Movie
import androidx.compose.material.icons.rounded.Palette
import androidx.compose.material.icons.rounded.MusicNote
import androidx.compose.material.icons.rounded.OpenInNew
import androidx.compose.material.icons.rounded.Pause
import androidx.compose.material.icons.rounded.Person
import androidx.compose.material.icons.rounded.PhoneAndroid
import androidx.compose.material.icons.rounded.PhotoLibrary
import androidx.compose.material.icons.rounded.PictureAsPdf
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.PowerSettingsNew
import androidx.compose.material.icons.rounded.QrCodeScanner
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Replay
import androidx.compose.material.icons.rounded.RestartAlt
import androidx.compose.material.icons.rounded.SaveAlt
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material.icons.rounded.Security
import androidx.compose.material.icons.rounded.Share
import androidx.compose.material.icons.rounded.Shield
import androidx.compose.material.icons.rounded.Sort
import androidx.compose.material.icons.rounded.Speed
import androidx.compose.material.icons.rounded.Star
import androidx.compose.material.icons.rounded.StarBorder
import androidx.compose.material.icons.rounded.Storage
import androidx.compose.material.icons.rounded.SubdirectoryArrowLeft
import androidx.compose.material.icons.rounded.SwapVert
import androidx.compose.material.icons.rounded.SystemUpdate
import androidx.compose.material.icons.rounded.TableChart
import androidx.compose.material.icons.rounded.Terminal
import androidx.compose.material.icons.rounded.Tune
import androidx.compose.material.icons.rounded.UploadFile
import androidx.compose.material.icons.rounded.VerifiedUser
import androidx.compose.material.icons.rounded.ViewList
import androidx.compose.material.icons.rounded.Visibility
import androidx.compose.material.icons.rounded.VpnKey
import androidx.compose.material.icons.rounded.WarningAmber
import androidx.compose.material.icons.rounded.ZoomIn
import androidx.compose.material.icons.rounded.ZoomOut
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CheckboxDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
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
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import androidx.core.content.IntentCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLEncoder
import java.util.Locale
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

// Unified Light + Dark Semantic Palette (WCAG-AA)
internal data class D1Palette(
    val canvas: Color,
    val card: Color,
    val surfaceElevated: Color,
    val border: Color,
    val inkPrimary: Color,
    val inkSecondary: Color,
    val inkMuted: Color,
    val cobalt: Color,
    val cobaltSoft: Color,
    val cobaltBorder: Color,
    val green: Color,
    val greenSoft: Color,
    val greenBorder: Color,
    val amber: Color,
    val amberSoft: Color,
    val amberBorder: Color,
    val danger: Color,
    val dangerSoft: Color,
    val dangerBorder: Color,
    val violet: Color,
    val violetSoft: Color,
    val slate: Color,
    val slateSoft: Color
)

internal val D1LightPalette = D1Palette(
    canvas = Color(0xFFF5F5F7),
    card = Color(0xFFFFFFFF),
    surfaceElevated = Color(0xFFECEFF4),
    border = Color(0xFFE5E7EB),
    inkPrimary = Color(0xFF1D1D1F),
    inkSecondary = Color(0xFF57606A),
    inkMuted = Color(0xFF57606A),
    cobalt = Color(0xFF0071E3),
    cobaltSoft = Color(0xFFEBF5FF),
    cobaltBorder = Color(0xFFBFDBFE),
    green = Color(0xFF16A34A),
    greenSoft = Color(0xFFECFDF5),
    greenBorder = Color(0xFFBBF7D0),
    amber = Color(0xFFB45309),
    amberSoft = Color(0xFFFFFBEB),
    amberBorder = Color(0xFFFDE68A),
    danger = Color(0xFFDC2626),
    dangerSoft = Color(0xFFFEF2F2),
    dangerBorder = Color(0xFFFECACA),
    violet = Color(0xFF6D28D9),
    violetSoft = Color(0xFFF5F3FF),
    slate = Color(0xFF57606A),
    slateSoft = Color(0xFFF1F5F9)
)

internal val D1DarkPalette = D1Palette(
    canvas = Color(0xFF0B0C0E),
    card = Color(0xFF14161A),
    surfaceElevated = Color(0xFF1C1F26),
    border = Color(0xFF2A2F3A),
    inkPrimary = Color(0xFFF3F4F6),
    inkSecondary = Color(0xFFA8B3CF),
    inkMuted = Color(0xFF8B949E),
    cobalt = Color(0xFF4F8BFF),
    cobaltSoft = Color(0xFF17253F),
    cobaltBorder = Color(0xFF284374),
    green = Color(0xFF34D399),
    greenSoft = Color(0xFF0F2922),
    greenBorder = Color(0xFF1C4F3E),
    amber = Color(0xFFFBBF24),
    amberSoft = Color(0xFF2D220D),
    amberBorder = Color(0xFF5C4214),
    danger = Color(0xFFF87171),
    dangerSoft = Color(0xFF2F1517),
    dangerBorder = Color(0xFF5D262B),
    violet = Color(0xFFA78BFA),
    violetSoft = Color(0xFF23193A),
    slate = Color(0xFF8B949E),
    slateSoft = Color(0xFF1C1F26)
)

internal val LocalD1Palette = staticCompositionLocalOf { D1LightPalette }

private val D1Canvas: Color @Composable get() = LocalD1Palette.current.canvas
private val D1Card: Color @Composable get() = LocalD1Palette.current.card
private val D1Border: Color @Composable get() = LocalD1Palette.current.border
private val D1InkPrimary: Color @Composable get() = LocalD1Palette.current.inkPrimary
private val D1InkSecondary: Color @Composable get() = LocalD1Palette.current.inkSecondary
private val D1InkMuted: Color @Composable get() = LocalD1Palette.current.inkMuted
private val D1Cobalt: Color @Composable get() = LocalD1Palette.current.cobalt
private val D1CobaltSoft: Color @Composable get() = LocalD1Palette.current.cobaltSoft
private val D1CobaltBorder: Color @Composable get() = LocalD1Palette.current.cobaltBorder
private val D1Green: Color @Composable get() = LocalD1Palette.current.green
private val D1GreenSoft: Color @Composable get() = LocalD1Palette.current.greenSoft
private val D1GreenBorder: Color @Composable get() = LocalD1Palette.current.greenBorder
private val D1Amber: Color @Composable get() = LocalD1Palette.current.amber
private val D1AmberSoft: Color @Composable get() = LocalD1Palette.current.amberSoft
private val D1AmberBorder: Color @Composable get() = LocalD1Palette.current.amberBorder
private val D1Danger: Color @Composable get() = LocalD1Palette.current.danger
private val D1DangerSoft: Color @Composable get() = LocalD1Palette.current.dangerSoft
private val D1DangerBorder: Color @Composable get() = LocalD1Palette.current.dangerBorder
private val D1Violet: Color @Composable get() = LocalD1Palette.current.violet
private val D1VioletSoft: Color @Composable get() = LocalD1Palette.current.violetSoft
private val D1Slate: Color @Composable get() = LocalD1Palette.current.slate
private val D1SlateSoft: Color @Composable get() = LocalD1Palette.current.slateSoft

private val D1LightColorScheme = lightColorScheme(
    primary = D1LightPalette.cobalt,
    onPrimary = Color.White,
    primaryContainer = D1LightPalette.cobaltSoft,
    onPrimaryContainer = D1LightPalette.cobalt,
    secondary = D1LightPalette.green,
    onSecondary = Color.White,
    secondaryContainer = D1LightPalette.greenSoft,
    onSecondaryContainer = D1LightPalette.green,
    background = D1LightPalette.canvas,
    onBackground = D1LightPalette.inkPrimary,
    surface = D1LightPalette.card,
    onSurface = D1LightPalette.inkPrimary,
    surfaceVariant = D1LightPalette.surfaceElevated,
    onSurfaceVariant = D1LightPalette.inkSecondary,
    outline = D1LightPalette.border,
    error = D1LightPalette.danger,
    onError = Color.White
)

private val D1DarkColorScheme = darkColorScheme(
    primary = D1DarkPalette.cobalt,
    onPrimary = Color(0xFF0B0C0E),
    primaryContainer = D1DarkPalette.cobaltSoft,
    onPrimaryContainer = D1DarkPalette.cobalt,
    secondary = D1DarkPalette.green,
    onSecondary = Color(0xFF0B0C0E),
    secondaryContainer = D1DarkPalette.greenSoft,
    onSecondaryContainer = D1DarkPalette.green,
    background = D1DarkPalette.canvas,
    onBackground = D1DarkPalette.inkPrimary,
    surface = D1DarkPalette.card,
    onSurface = D1DarkPalette.inkPrimary,
    surfaceVariant = D1DarkPalette.surfaceElevated,
    onSurfaceVariant = D1DarkPalette.inkSecondary,
    outline = D1DarkPalette.border,
    error = D1DarkPalette.danger,
    onError = Color(0xFF0B0C0E)
)

private val TnumStyle = TextStyle(fontFeatureSettings = "tnum")

private enum class BadgeTone {
    GREEN,
    AMBER,
    BLUE_MUTED,
    MUTED
}

private data class HostLinkBadge(
    val label: String,
    val isConnected: Boolean,
    val isPunching: Boolean,
    val phaseDetail: String = "",
    val attemptCount: Int = 0,
    val rttMs: Double? = null,
    val pathKind: String = "",
    val tone: BadgeTone
)

private data class MoonlightClientInfo(
    val packageName: String,
    val appLabel: String
)

private data class PathCrumb(
    val label: String,
    val path: String
)

private data class CachedFolderState(
    val browsingPath: String? = null,
    val entries: List<FileEntry> = emptyList(),
    val scrollIndex: Int = 0,
    val scrollOffset: Int = 0,
    val navBackStack: List<String?> = emptyList()
)

/**
 * Process-level cache preserving per-host file browser state across tab switches,
 * transient channel changes, and Android background/resume cycles.
 */
private object FileBrowserStateCache {
    private val map = ConcurrentHashMap<String, CachedFolderState>()

    fun get(hostId: String): CachedFolderState =
        if (hostId.isBlank()) CachedFolderState() else map[hostId] ?: CachedFolderState()

    fun updateFolder(
        hostId: String,
        path: String?,
        entries: List<FileEntry>,
        navBackStack: List<String?>? = null
    ) {
        if (hostId.isBlank()) return
        map.compute(hostId) { _, existing ->
            val base = existing ?: CachedFolderState()
            val dirChanged = base.browsingPath != path
            base.copy(
                browsingPath = path,
                entries = entries,
                scrollIndex = if (dirChanged) 0 else base.scrollIndex,
                scrollOffset = if (dirChanged) 0 else base.scrollOffset,
                navBackStack = navBackStack ?: base.navBackStack
            )
        }
    }

    fun updateScroll(hostId: String, path: String?, index: Int, offset: Int) {
        if (hostId.isBlank()) return
        map.compute(hostId) { _, existing ->
            val base = existing ?: CachedFolderState(browsingPath = path)
            if (base.browsingPath == path) {
                base.copy(scrollIndex = index.coerceAtLeast(0), scrollOffset = offset.coerceAtLeast(0))
            } else {
                base
            }
        }
    }
}

private val KNOWN_MOONLIGHT_PACKAGES = listOf(
    "com.limelight",
    "com.limelight.noir",
    "com.limelight.artemis",
    "com.limelight.root",
    "com.limelight.debug",
    "com.limelight.wang",
    "com.limelight.zwm",
    "com.moonlight_stream.moonlight"
)

class MainActivity : ComponentActivity() {

    private val pendingDeepLinkBind = MutableStateFlow<BindPayload?>(null)
    private val pendingSharedUris = MutableStateFlow<List<Uri>>(emptyList())

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        PreviewCacheManager.sweepAsync(applicationContext)
        enableEdgeToEdge()
        handleIncomingIntent(intent)
        setContent {
            val context = LocalContext.current
            val bindStore = remember { BindStore(context) }
            var themeMode by remember { mutableStateOf(bindStore.themeMode) }
            val systemDark = isSystemInDarkTheme()
            val isDark = when (themeMode) {
                "dark" -> true
                "light" -> false
                else -> systemDark
            }
            DisposableEffect(isDark) {
                val style = if (isDark) {
                    SystemBarStyle.dark(android.graphics.Color.TRANSPARENT)
                } else {
                    SystemBarStyle.light(
                        android.graphics.Color.TRANSPARENT,
                        android.graphics.Color.TRANSPARENT
                    )
                }
                enableEdgeToEdge(statusBarStyle = style, navigationBarStyle = style)
                onDispose {}
            }
            CompositionLocalProvider(LocalD1Palette provides if (isDark) D1DarkPalette else D1LightPalette) {
                MaterialTheme(colorScheme = if (isDark) D1DarkColorScheme else D1LightColorScheme) {
                    P2pRemoteApp(
                        pendingDeepLinkBind = pendingDeepLinkBind,
                        onConsumeDeepLinkBind = { pendingDeepLinkBind.value = null },
                        pendingSharedUris = pendingSharedUris,
                        onConsumeSharedUris = { pendingSharedUris.value = emptyList() },
                        themeMode = themeMode,
                        onThemeModeChange = { next ->
                            themeMode = next
                            bindStore.themeMode = next
                        }
                    )
                }
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleIncomingIntent(intent)
    }

    private fun handleIncomingIntent(intent: Intent?) {
        if (intent == null) return
        val action = intent.action
        if (action == Intent.ACTION_SEND || action == Intent.ACTION_SEND_MULTIPLE) {
            val uris = LinkedHashSet<Uri>()
            if (action == Intent.ACTION_SEND) {
                IntentCompat.getParcelableExtra(intent, Intent.EXTRA_STREAM, Uri::class.java)?.let {
                    uris.add(it)
                }
            } else {
                IntentCompat.getParcelableArrayListExtra(intent, Intent.EXTRA_STREAM, Uri::class.java)
                    ?.forEach { uris.add(it) }
            }
            intent.clipData?.let { clip ->
                for (i in 0 until clip.itemCount) {
                    clip.getItemAt(i)?.uri?.let { uris.add(it) }
                }
            }
            if (uris.isNotEmpty()) {
                pendingSharedUris.value = uris.toList()
                return
            }
        }
        val data = intent.dataString ?: return
        val parsed = BindUriParser.parse(data) ?: return
        pendingDeepLinkBind.value = parsed
    }
}

@Composable
private fun P2pRemoteApp(
    pendingDeepLinkBind: MutableStateFlow<BindPayload?>,
    onConsumeDeepLinkBind: () -> Unit,
    pendingSharedUris: MutableStateFlow<List<Uri>>,
    onConsumeSharedUris: () -> Unit,
    themeMode: String = "system",
    onThemeModeChange: (String) -> Unit = {}
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val bindStore = remember { BindStore(context) }
    val status by P2pForegroundService.statusFlow.collectAsState()
    val isThirdPartyVpnActive by P2pForegroundService.isThirdPartyVpnActive.collectAsState()
    val isWakeLockHeld by P2pForegroundService.isWakeLockHeldFlow.collectAsState()
    val isWifiLockHeld by P2pForegroundService.isWifiLockHeldFlow.collectAsState()
    val isWifiLockLowLatency by P2pForegroundService.isWifiLockLowLatencyFlow.collectAsState()
    val allTransfers by TransferManager.transfers.collectAsState()
    val deepLinkBind by pendingDeepLinkBind.collectAsState()
    val sharedUris by pendingSharedUris.collectAsState()

    var selectedTab by remember { mutableIntStateOf(0) }
    var forceProxyChannelTick by remember { mutableIntStateOf(0) }
    var showQrScanner by remember { mutableStateOf(false) }
    var showManualBindDialog by remember { mutableStateOf(false) }
    var showHostDetailId by remember { mutableStateOf<String?>(null) }
    var moonlightGuideHost by remember { mutableStateOf<DeviceItem?>(null) }
    var showTransferQueueSheet by remember { mutableStateOf(false) }
    var dismissedTransferSignature by remember { mutableStateOf<String?>(null) }

    var controllerUrl by remember { mutableStateOf(bindStore.controllerUrl) }
    var fallbackControllerUrl by remember { mutableStateOf(bindStore.fallbackControllerUrl) }
    var masterToken by remember { mutableStateOf(bindStore.masterToken) }

    LaunchedEffect(controllerUrl, fallbackControllerUrl) {
        ControllerClient.registerFallbackUrl(controllerUrl, fallbackControllerUrl)
    }
    var activeHostId by remember { mutableStateOf(bindStore.activeHostId) }
    var transferHostId by remember { mutableStateOf(bindStore.activeHostId) }
    var peerAddr by remember { mutableStateOf(bindStore.peerAddr) }
    var pskB64 by remember { mutableStateOf(bindStore.pskB64) }
    var enableFec by remember { mutableStateOf(bindStore.enableFec) }
    var enableVpnMode by remember { mutableStateOf(bindStore.enableVpnMode) }
    val isVpnRunning by P2pVpnService.isVpnRunning.collectAsState()
    val activeVpnIp by P2pVpnService.activeVirtualIp.collectAsState()
    var vpnPermissionNeeded by remember { mutableStateOf(false) }

    var devices by remember { mutableStateOf<List<DeviceItem>>(emptyList()) }
    var links by remember { mutableStateOf<List<LinkItem>>(emptyList()) }
    var networkConfig by remember { mutableStateOf(NetworkConfig()) }
    var isBoundVerified by remember { mutableStateOf(false) }
    var isSyncing by remember { mutableStateOf(false) }
    var bannerMessage by remember { mutableStateOf<Pair<String, Boolean>?>(null) } // message to isError
    var sunshineReachable by remember { mutableStateOf<Boolean?>(null) }
    var isProbingSunshine by remember { mutableStateOf(false) }
    var autoStartKey by remember { mutableStateOf<String?>(null) }
    var qrBindError by remember { mutableStateOf<String?>(null) }
    var qrVerifyAttemptSeq by remember { mutableIntStateOf(0) }
    var isVerifyingQr by remember { mutableStateOf(false) }
    var isSwitchingHost by remember { mutableStateOf(false) }
    var isReconnecting by remember { mutableStateOf(false) }
    var isRefreshingMetrics by remember { mutableStateOf(false) }
    var isPruningOffline by remember { mutableStateOf(false) }
    var deletingHostId by remember { mutableStateOf<String?>(null) }
    var hasAllFilesPermission by remember { mutableStateOf(hasAllFilesAccess(context)) }
    var sharedRoots by remember { mutableStateOf(computeAndroidFsAllowedRoots(context)) }
    var keepaliveState by remember { mutableStateOf(KeepaliveHelper.readState(context)) }
    var hasPromptedNotifications by remember { mutableStateOf(false) }
    var availableUpdate by remember { mutableStateOf<AppUpdateInfo?>(null) }
    var updateBannerDismissed by remember { mutableStateOf(false) }
    var isCheckingUpdate by remember { mutableStateOf(false) }
    var showUpdateDialog by remember { mutableStateOf(false) }
    var updateStatusText by remember { mutableStateOf("v${BuildConfig.VERSION_NAME} (${BuildConfig.VERSION_CODE})") }
    val networkWriteMutex = remember { Mutex() }

    val checkAppUpdate: (Boolean) -> Unit = { silent ->
        if (!isCheckingUpdate) {
            scope.launch {
                isCheckingUpdate = true
                try {
                    val res = ControllerClient.checkAppUpdate(controllerUrl, masterToken)
                    res.onSuccess { info ->
                        val newer = info.available &&
                            info.downloadUrl.isNotBlank() &&
                            isNewerAppVersion(
                                localCode = BuildConfig.VERSION_CODE,
                                localName = BuildConfig.VERSION_NAME,
                                remoteCode = info.versionCode,
                                remoteName = info.versionName
                            )
                        if (newer) {
                            availableUpdate = info
                            updateBannerDismissed = false
                            updateStatusText = "发现新版本 v${info.versionName}"
                            if (!silent) showUpdateDialog = true
                        } else {
                            availableUpdate = null
                            updateStatusText = "已是最新 · v${BuildConfig.VERSION_NAME}"
                            if (!silent) {
                                bannerMessage = "当前已是最新版本 v${BuildConfig.VERSION_NAME}" to false
                            }
                        }
                    }.onFailure { err ->
                        if (!silent) {
                            bannerMessage = "检查更新失败：${UserFacingMessages.failureToChinese(err.message)}" to true
                        }
                    }
                } finally {
                    isCheckingUpdate = false
                }
            }
        }
    }

    val selfDeviceId = remember { bindStore.deviceId }
    val clipboard = LocalClipboardManager.current
    val lifecycleOwner = LocalLifecycleOwner.current
    var isResumed by remember {
        mutableStateOf(lifecycleOwner.lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED))
    }

    val notificationPermissionLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.RequestPermission()
    ) {
        keepaliveState = KeepaliveHelper.readState(context)
    }

    val requestNotificationPermissionOrSettings: () -> Unit = {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            !KeepaliveHelper.hasNotificationPermission(context) &&
            !hasPromptedNotifications
        ) {
            hasPromptedNotifications = true
            notificationPermissionLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
        } else {
            KeepaliveHelper.openNotificationSettings(context)
        }
    }

    val handleQuickKeepaliveSetup: () -> Unit = {
        when {
            !keepaliveState.notificationsEnabled -> requestNotificationPermissionOrSettings()
            !keepaliveState.effectiveBatteryReady -> KeepaliveHelper.requestIgnoreBatteryOptimizations(context)
            else -> KeepaliveHelper.openOemBackgroundSettings(context)
        }
    }

    val confirmKeepaliveCompleted: () -> Unit = {
        KeepaliveHelper.setOemBackgroundConfirmed(context, true)
        if (!keepaliveState.batteryOptimizationIgnored) {
            KeepaliveHelper.setBatteryWhitelistConfirmed(context, true)
        }
        keepaliveState = KeepaliveHelper.readState(context)
        bannerMessage = "已手动确认完成电池白名单与厂商后台设置；系统仍可能在极端省电时回收后台" to false
    }

    val hostDevices = remember(devices, selfDeviceId) {
        devices.filterNot { it.deviceId == selfDeviceId && it.os.equals("android", ignoreCase = true) }
    }

    val activeSunshineTargetId = remember(networkConfig, selfDeviceId) {
        BindUriParser.activeSunshineTarget(networkConfig, selfDeviceId).orEmpty()
    }
    val activeSunshineHostName = remember(hostDevices, activeSunshineTargetId) {
        if (activeSunshineTargetId.isBlank()) {
            ""
        } else {
            hostDevices.firstOrNull { it.deviceId == activeSunshineTargetId }
                ?.let { host -> host.name.ifBlank { host.deviceId } }
                ?: activeSunshineTargetId
        }
    }

    val isTunModeRequested = remember(networkConfig.mode) {
        networkConfig.mode.equals("tun_overlay", ignoreCase = true) ||
            networkConfig.mode.equals("both", ignoreCase = true)
    }
    val selfVirtualIp = remember(networkConfig, selfDeviceId, status.tunIp) {
        networkConfig.members
            .firstOrNull { it.deviceId == selfDeviceId }
            ?.virtualIp
            ?.substringBefore('/')
            ?.trim()
            ?.takeIf { it.isNotEmpty() }
            ?: status.tunIp?.substringBefore('/')?.trim()?.takeIf { it.isNotEmpty() }
            ?: P2pVpnService.DEFAULT_ADDRESS
    }
    val selfVirtualPrefix = remember(networkConfig.virtualCidr) {
        networkConfig.virtualCidr.substringAfter('/', "").trim().toIntOrNull()?.coerceIn(8, 30)
            ?: P2pVpnService.DEFAULT_PREFIX
    }
    val peerSharedRoutes = remember(networkConfig.members, selfDeviceId) {
        networkConfig.members
            .filter { it.deviceId != selfDeviceId }
            .flatMap { it.sharedRoutes }
            .map { it.trim() }
            .filter { it.isNotEmpty() }
            .distinct()
    }
    val startVpnWithNetworkConfig: (Boolean) -> Unit = { useFec ->
        val vpnIntent = Intent(context, P2pVpnService::class.java).apply {
            action = P2pVpnService.ACTION_START_VPN
            putExtra(P2pVpnService.EXTRA_VIRTUAL_IP, selfVirtualIp)
            putExtra(P2pVpnService.EXTRA_VIRTUAL_PREFIX, selfVirtualPrefix)
            putExtra(P2pVpnService.EXTRA_VIRTUAL_SUBNET, networkConfig.virtualCidr)
            putStringArrayListExtra(P2pVpnService.EXTRA_SHARED_ROUTES, ArrayList(peerSharedRoutes))
            putExtra(P2pVpnService.EXTRA_ENABLE_FEC, useFec)
        }
        runCatching {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                context.startForegroundService(vpnIntent)
            } else {
                context.startService(vpnIntent)
            }
        }.onFailure { err ->
            enableVpnMode = false
            bindStore.enableVpnMode = false
            bannerMessage = "启动虚拟网卡服务失败：${err.message ?: err.javaClass.simpleName}" to true
        }
    }

    val vpnPrepareLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.StartActivityForResult()
    ) { result ->
        if (result.resultCode == Activity.RESULT_OK) {
            vpnPermissionNeeded = false
            enableVpnMode = true
            bindStore.enableVpnMode = true
            startVpnWithNetworkConfig(enableFec)
            bannerMessage = "已开启虚拟网卡组网 ($selfVirtualIp/$selfVirtualPrefix)" to false
        } else {
            enableVpnMode = false
            bindStore.enableVpnMode = false
            vpnPermissionNeeded = isTunModeRequested
            bannerMessage = "未授予 VPN 权限，保持默认免 VPN 模式" to true
        }
    }

    val requestStartTunVpn: () -> Unit = {
        val prepare = VpnService.prepare(context)
        if (prepare == null) {
            vpnPermissionNeeded = false
            enableVpnMode = true
            bindStore.enableVpnMode = true
            startVpnWithNetworkConfig(enableFec)
            bannerMessage = "已启动虚拟网卡组网 ($selfVirtualIp/$selfVirtualPrefix)" to false
        } else {
            vpnPrepareLauncher.launch(prepare)
        }
    }

    LaunchedEffect(
        networkConfig.mode,
        selfVirtualIp,
        selfVirtualPrefix,
        networkConfig.virtualCidr,
        peerSharedRoutes,
        isVpnRunning,
        activeVpnIp,
        isBoundVerified
    ) {
        if (!isBoundVerified) return@LaunchedEffect
        if (isTunModeRequested) {
            val prepare = VpnService.prepare(context)
            if (prepare == null) {
                vpnPermissionNeeded = false
                if (!isVpnRunning || activeVpnIp != selfVirtualIp) {
                    enableVpnMode = true
                    startVpnWithNetworkConfig(enableFec)
                }
            } else {
                vpnPermissionNeeded = true
            }
        } else if (networkConfig.mode.equals("port_forward", ignoreCase = true)) {
            vpnPermissionNeeded = false
            if (isVpnRunning && !bindStore.enableVpnMode) {
                enableVpnMode = false
                runCatching {
                    context.startService(
                        Intent(context, P2pVpnService::class.java).apply {
                            action = P2pVpnService.ACTION_STOP_VPN
                        }
                    )
                }
            }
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
        val allowedRoots = computeAndroidFsAllowedRoots(context)
        sharedRoots = allowedRoots
        val cfg = P2pConfig(
            pskB64 = resolvedPsk,
            peerAddr = resolvedPeer,
            signalingUrl = url,
            fallbackControllerUrls = listOfNotNull(fallbackControllerUrl?.takeIf { it.isNotBlank() }),
            deviceId = selfDeviceId,
            peerDeviceId = resolvedDevice,
            masterToken = tok,
            forwards = P2pPresets.sunshineMoonlight().map { it.toForwardSpec() },
            udpFecK = if (useFec) 4 else 0,
            allowRelay = false,
            enableTun = enableVpnMode,
            fsEnabled = true,
            fsAllowedRoots = allowedRoots
        )
        val intent = Intent(context, P2pForegroundService::class.java).apply {
            action = P2pForegroundService.ACTION_START
            putExtra(P2pForegroundService.EXTRA_CONFIG_JSON, cfg.toJson())
        }
        val startServiceResult = runCatching {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                context.startForegroundService(intent)
            } else {
                context.startService(intent)
            }
        }
        if (startServiceResult.isFailure) {
            val err = startServiceResult.exceptionOrNull()
            bannerMessage = "后台启动隧道服务受限，请切回前台重试：${err?.message ?: "系统限制"}" to true
        } else {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
                !KeepaliveHelper.hasNotificationPermission(context) &&
                !hasPromptedNotifications
            ) {
                hasPromptedNotifications = true
                notificationPermissionLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
            }
            if (enableVpnMode || isTunModeRequested) {
                val prepare = VpnService.prepare(context)
                if (prepare == null) {
                    vpnPermissionNeeded = false
                    startVpnWithNetworkConfig(useFec)
                } else if (enableVpnMode) {
                    vpnPrepareLauncher.launch(prepare)
                } else {
                    vpnPermissionNeeded = true
                }
            }
        }
    }

    val refreshLiveControllerData: suspend () -> Unit = {
        val url = bindStore.controllerUrl
        val tok = bindStore.masterToken
        if (url.isNotBlank() && tok.isNotBlank()) {
            val (devRes, linkRes) = coroutineScope {
                val devDef = async(Dispatchers.IO) { ControllerClient.fetchDevices(url, tok) }
                val linkDef = async(Dispatchers.IO) { ControllerClient.fetchLinks(url, tok) }
                devDef.await() to linkDef.await()
            }
            devRes.onSuccess { list ->
                isBoundVerified = true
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
            }.onFailure { err ->
                val msg = err.message.orEmpty()
                if (msg.contains("401") || msg.contains("unauthorized", ignoreCase = true) || msg.contains("未授权")) {
                    isBoundVerified = false
                }
            }
            linkRes.onSuccess { links = it }
        }
    }

    val syncFromController: () -> Unit = {
        val url = bindStore.controllerUrl
        val tok = bindStore.masterToken
        if (url.isNotBlank() && tok.isNotBlank()) {
            scope.launch {
                isSyncing = true
                try {
                    val (devRes, linkRes, netRes) = coroutineScope {
                        val devDef = async(Dispatchers.IO) { ControllerClient.fetchDevices(url, tok) }
                        val linkDef = async(Dispatchers.IO) { ControllerClient.fetchLinks(url, tok) }
                        val netDef = async(Dispatchers.IO) { ControllerClient.fetchNetwork(url, tok) }
                        Triple(devDef.await(), linkDef.await(), netDef.await())
                    }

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
                                bannerMessage = "自动注册本机到网络配置失败：${UserFacingMessages.failureToChinese(err.message)}" to true
                            }
                        }
                    }

                    devRes.onSuccess { list ->
                        isBoundVerified = true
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
                        if (P2pForegroundService.isEngineActive()) {
                            autoStartKey = key
                        } else if (autoStartKey != key) {
                            autoStartKey = key
                            startTunnel(resolvedTarget?.preferredPeerAddr, activeHostId, null)
                        }
                    }.onFailure { err ->
                        val msg = err.message.orEmpty()
                        if (msg.contains("401") || msg.contains("unauthorized", ignoreCase = true) || msg.contains("未授权")) {
                            isBoundVerified = false
                            bannerMessage = "连接控制中心失败：${UserFacingMessages.failureToChinese(msg)}" to true
                        } else {
                            bannerMessage = "同步设备失败：${UserFacingMessages.failureToChinese(msg)}" to true
                        }
                    }
                    linkRes.onSuccess { links = it }
                } finally {
                    isSyncing = false
                }
            }
        }
    }

    val pruneOfflineDevices: () -> Unit = {
        val url = bindStore.controllerUrl
        val tok = bindStore.masterToken
        if (url.isBlank() || tok.isBlank()) {
            bannerMessage = "请先绑定控制中心" to true
        } else if (!isPruningOffline) {
            scope.launch {
                isPruningOffline = true
                try {
                    val offlineIds = hostDevices.filterNot { it.online }.map { it.deviceId }
                    if (offlineIds.isEmpty()) {
                        bannerMessage = "当前没有离线设备" to true
                        return@launch
                    }
                    ControllerClient.pruneOfflineDevices(url, tok, offlineIds)
                        .onSuccess { count ->
                            bannerMessage = if (count > 0) {
                                "已清除 $count 台离线设备" to false
                            } else {
                                "未清除任何离线设备" to true
                            }
                            if (showHostDetailId != null && offlineIds.contains(showHostDetailId)) {
                                showHostDetailId = null
                            }
                            syncFromController()
                        }
                        .onFailure { err ->
                            bannerMessage = "清除离线设备失败：${UserFacingMessages.failureToChinese(err.message)}" to true
                        }
                } finally {
                    isPruningOffline = false
                }
            }
        }
    }

    val removeOfflineHost: (DeviceItem) -> Unit = { host ->
        val url = bindStore.controllerUrl
        val tok = bindStore.masterToken
        if (url.isBlank() || tok.isBlank()) {
            bannerMessage = "请先绑定控制中心" to true
        } else if (deletingHostId == null) {
            scope.launch {
                deletingHostId = host.deviceId
                try {
                    ControllerClient.deleteDevice(url, tok, host.deviceId)
                        .onSuccess {
                            bannerMessage = "已移除设备「${host.name.ifBlank { host.deviceId }}」" to false
                            if (showHostDetailId == host.deviceId) {
                                showHostDetailId = null
                            }
                            if (activeHostId == host.deviceId) {
                                activeHostId = ""
                            }
                            if (transferHostId == host.deviceId) {
                                transferHostId = ""
                            }
                            syncFromController()
                        }
                        .onFailure { err ->
                            bannerMessage = "移除设备失败：${UserFacingMessages.failureToChinese(err.message)}" to true
                        }
                } finally {
                    deletingHostId = null
                }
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
                    bannerMessage = "更新应急文件代理设置失败：${UserFacingMessages.failureToChinese(err.message)}" to true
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
            val verify = ControllerClient.verifyToken(
                controllerUrl = payload.controllerUrl,
                token = payload.token,
                fallbackControllerUrl = payload.fallbackControllerUrl
            )
            if (verify.getOrDefault(false)) {
                bindStore.saveBind(payload)
                controllerUrl = payload.controllerUrl
                fallbackControllerUrl = payload.fallbackControllerUrl
                ControllerClient.registerFallbackUrl(payload.controllerUrl, payload.fallbackControllerUrl)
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
                val msg = UserFacingMessages.failureToChinese(
                    verify.exceptionOrNull()?.message ?: "Token 无效或无法访问控制中心"
                )
                qrBindError = "绑定验证失败：$msg"
                qrVerifyAttemptSeq += 1
                bannerMessage = "绑定失败：$msg" to true
            }
            isVerifyingQr = false
            isSyncing = false
        }
    }

    val stopTunnel: () -> Unit = {
        runCatching {
            context.startService(
                Intent(context, P2pForegroundService::class.java).apply {
                    action = P2pForegroundService.ACTION_STOP
                }
            )
        }
        runCatching {
            context.startService(
                Intent(context, P2pVpnService::class.java).apply {
                    action = P2pVpnService.ACTION_STOP_VPN
                }
            )
        }
        sunshineReachable = false
    }

    val openMoonlightApp: (String) -> Unit = { _ ->
        scope.launch {
            val detected = withContext(Dispatchers.IO) { detectInstalledMoonlightApps(context) }
            val targetClient = detected.firstOrNull()
            val launch = targetClient?.let { context.packageManager.getLaunchIntentForPackage(it.packageName) }
            if (launch != null) {
                launch.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_RESET_TASK_IF_NEEDED)
                runCatching { context.startActivity(launch) }.onFailure { err ->
                    bannerMessage = "启动 Moonlight 失败: ${err.message}" to true
                }
            } else {
                bannerMessage = "未检测到 Moonlight / Artemis，请先安装后再手动添加 127.0.0.1:47989" to true
            }
        }
    }

    val ensureSunshineProvisioned: suspend (DeviceItem, Boolean) -> Unit = { host, announce ->
        activeHostId = host.deviceId
        bindStore.activeHostId = host.deviceId
        val isControllerMode = controllerUrl.isNotBlank() && masterToken.isNotBlank()
        val currentRulesForHost = networkConfig.portMappings.filter { rule ->
            rule.enabled &&
                rule.sourceDeviceId == selfDeviceId &&
                rule.targetDeviceId == host.deviceId &&
                (rule.preset.equals("sunshine", ignoreCase = true) ||
                    rule.id.startsWith("sunshine-", ignoreCase = true))
        }
        val needsProvision = currentRulesForHost.size < 9 ||
            BindUriParser.activeSunshineTarget(networkConfig, selfDeviceId) != host.deviceId

        if (needsProvision) {
            if (isControllerMode) {
                val saveRes = mutateAndSaveNetwork(controllerUrl, masterToken) { fresh ->
                    BindUriParser.switchSunshineTarget(fresh, selfDeviceId, host.deviceId)
                }
                saveRes.onSuccess { (_, pushed) ->
                    if (announce) {
                        bannerMessage = "已为 ${host.name} 下发 9 端口 Sunshine 规则 (已推送至 $pushed 台设备)" to false
                    }
                }.onFailure { err ->
                    networkConfig = BindUriParser.switchSunshineTarget(networkConfig, selfDeviceId, host.deviceId)
                    bannerMessage = "已本地切换目标，推送失败: ${err.message}" to true
                }
            } else {
                networkConfig = BindUriParser.switchSunshineTarget(networkConfig, selfDeviceId, host.deviceId)
            }
        }

        if (!P2pForegroundService.isEngineActive() || !isControllerMode) {
            autoStartKey = "$controllerUrl|${host.deviceId}"
            startTunnel(host.preferredPeerAddr, host.deviceId, null)
        }
    }

    val launchMoonlightForHost: (DeviceItem) -> Unit = { host ->
        scope.launch {
            isSwitchingHost = true
            try {
                ensureSunshineProvisioned(host, true)
                moonlightGuideHost = host
            } finally {
                isSwitchingHost = false
            }
        }
    }

    val triggerReconnectForHost: (String) -> Unit = { targetId ->
        scope.launch {
            isReconnecting = true
            try {
                val url = controllerUrl.trim()
                val tok = masterToken.trim()
                if (url.isNotBlank() && tok.isNotBlank() && targetId.isNotBlank()) {
                    ControllerClient.triggerReconnect(url, tok, targetId)
                        .onFailure { err ->
                            bannerMessage = "触发远端重连失败：${UserFacingMessages.failureToChinese(err.message)}" to true
                        }
                }
                if (P2pForegroundService.isEngineActive()) {
                    withContext(Dispatchers.IO) {
                        P2pForegroundService.withActiveHandle { h -> P2pNative.nativeReconnect(h) }
                        P2pForegroundService.refreshStatus()
                    }
                } else {
                    val hostObj = hostDevices.firstOrNull { it.deviceId == targetId }
                    autoStartKey = "$controllerUrl|$targetId"
                    startTunnel(hostObj?.preferredPeerAddr, targetId, null)
                }
                bannerMessage = "已请求立即重连，正在重新探测直连路径…" to false
            } finally {
                isReconnecting = false
            }
        }
    }

    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event ->
            when (event) {
                Lifecycle.Event.ON_RESUME -> {
                    isResumed = true
                    keepaliveState = KeepaliveHelper.readState(context)
                    val nowGranted = hasAllFilesAccess(context)
                    val nowRoots = computeAndroidFsAllowedRoots(context)
                    val changed = nowGranted != hasAllFilesPermission || nowRoots != sharedRoots
                    hasAllFilesPermission = nowGranted
                    sharedRoots = nowRoots
                    if (changed && P2pForegroundService.isEngineActive()) {
                        startTunnel(null, activeHostId, null)
                    }
                    scope.launch {
                        withContext(Dispatchers.IO) { P2pForegroundService.refreshStatus() }
                        if (bindStore.isBound()) refreshLiveControllerData()
                    }
                }
                Lifecycle.Event.ON_PAUSE, Lifecycle.Event.ON_STOP -> {
                    isResumed = false
                }
                else -> {}
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }

    LaunchedEffect(Unit) {
        if (bindStore.isBound()) {
            if (!P2pForegroundService.isEngineActive()) {
                startTunnel(null, activeHostId, null)
            }
            syncFromController()
        }
        delay(2_500L)
        checkAppUpdate(true)
    }

    // Foreground-only live status & controller data polling (stops when paused/switched to Moonlight).
    LaunchedEffect(controllerUrl, masterToken, isResumed) {
        if (!isResumed) return@LaunchedEffect
        var tick = 0
        while (true) {
            delay(1_500L)
            withContext(Dispatchers.IO) { P2pForegroundService.refreshStatus() }
            tick += 1
            if (tick % 2 == 0 && bindStore.isBound()) {
                refreshLiveControllerData()
            }
        }
    }

    // Foreground-only Sunshine probe (never hammers 127.0.0.1:47989 while backgrounded in Moonlight).
    // Background status polling and auto-heal are owned by P2pForegroundService.
    val observedTargetId = showHostDetailId ?: activeHostId
    val isObservedPeerConnected = observedTargetId.isNotBlank() && status.isPeerConnected(observedTargetId)

    LaunchedEffect(controllerUrl, masterToken, isResumed, observedTargetId, isObservedPeerConnected) {
        if (!isResumed) return@LaunchedEffect
        val latest = withContext(Dispatchers.IO) {
            P2pForegroundService.refreshStatus()
        }
        if (observedTargetId.isNotBlank() && latest.isPeerConnected(observedTargetId)) {
            probeSunshine()
            if (controllerUrl.isNotBlank() && masterToken.isNotBlank()) {
                while (true) {
                    delay(15_000L)
                    if (P2pForegroundService.statusFlow.value.isPeerConnected(observedTargetId)) {
                        probeSunshine()
                    } else {
                        sunshineReachable = false
                    }
                }
            }
        } else {
            sunshineReachable = false
        }
    }

    BackHandler(enabled = showQrScanner) {
        qrBindError = null
        showQrScanner = false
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
                                    Triple("文件", Icons.Rounded.FolderOpen, Icons.Rounded.Folder),
                                    Triple("设置", Icons.Rounded.Tune, Icons.Rounded.Tune)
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
                val hasActiveTransfer = allTransfers.any {
                    it.status == TransferStatus.RUNNING ||
                        it.status == TransferStatus.PAUSED ||
                        it.status == TransferStatus.QUEUED
                }
                val topTransferSignature = allTransfers.firstOrNull()?.let { "${it.id}:${it.status}" }
                val showTopTransferBar = allTransfers.isNotEmpty() &&
                    (hasActiveTransfer || topTransferSignature != dismissedTransferSignature)
                if (showTopTransferBar) {
                    GlobalTransferBar(
                        transfers = allTransfers,
                        onOpenSheet = { showTransferQueueSheet = true },
                        onDismissOrClear = {
                            if (hasActiveTransfer) {
                                dismissedTransferSignature = topTransferSignature
                            } else {
                                TransferManager.clearCompleted()
                                dismissedTransferSignature = null
                            }
                        }
                    )
                }

                availableUpdate?.takeIf { !updateBannerDismissed }?.let { upd ->
                    Surface(
                        color = D1CobaltSoft,
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 16.dp, vertical = 6.dp)
                            .clickable { showUpdateDialog = true },
                        shape = RoundedCornerShape(14.dp),
                        border = BorderStroke(0.5.dp, D1CobaltBorder)
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            Icon(
                                imageVector = Icons.Rounded.SystemUpdate,
                                contentDescription = null,
                                tint = D1Cobalt,
                                modifier = Modifier.size(16.dp)
                            )
                            Text(
                                text = "发现新版本 v${upd.versionName} · 点击更新",
                                color = D1Cobalt,
                                fontSize = 12.sp,
                                fontWeight = FontWeight.SemiBold,
                                modifier = Modifier.weight(1f)
                            )
                            IconButton(
                                onClick = { updateBannerDismissed = true },
                                modifier = Modifier.size(22.dp)
                            ) {
                                Icon(
                                    imageVector = Icons.Rounded.Close,
                                    contentDescription = "关闭",
                                    tint = D1Cobalt,
                                    modifier = Modifier.size(14.dp)
                                )
                            }
                        }
                    }
                }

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

                BackHandler(enabled = detailHost != null) {
                    showHostDetailId = null
                }

                if (detailHost != null) {
                    HostDetailScreen(
                        host = detailHost,
                        selfDeviceId = selfDeviceId,
                        controllerLink = findSelfControllerLink(links, selfDeviceId, detailHost.deviceId),
                        networkConfig = networkConfig,
                        status = status,
                        isTunModeRequested = isTunModeRequested,
                        isVpnRunning = isVpnRunning || status.tunActive,
                        sunshineReachable = sunshineReachable,
                        isProbingSunshine = isProbingSunshine,
                        isSwitchingHost = isSwitchingHost,
                        isReconnecting = isReconnecting,
                        isThirdPartyVpnActive = isThirdPartyVpnActive,
                        keepaliveState = keepaliveState,
                        onSetupKeepalive = handleQuickKeepaliveSetup,
                        onConfirmKeepalive = confirmKeepaliveCompleted,
                        isActiveSunshine = detailHost.deviceId == activeSunshineTargetId,
                        activeSunshineTargetName = activeSunshineHostName,
                        onBack = { showHostDetailId = null },
                        onLaunchMoonlight = { launchMoonlightForHost(detailHost) },
                        onOpenMoonlightOnly = { openMoonlightApp(detailHost.name) },
                        onCopyLocalAddress = {
                            clipboard.setText(AnnotatedString("127.0.0.1:47989"))
                            bannerMessage = "已复制 127.0.0.1:47989，请在 Moonlight 点「+」手动添加" to false
                        },
                        onRetryDirect = {
                            triggerReconnectForHost(detailHost.deviceId)
                        },
                        onProbeSunshine = probeSunshine,
                        onOpenFiles = {
                            transferHostId = detailHost.deviceId
                            showHostDetailId = null
                            selectedTab = 1
                        },
                        onSwitchToProxyFiles = {
                            transferHostId = detailHost.deviceId
                            showHostDetailId = null
                            selectedTab = 1
                            forceProxyChannelTick += 1
                            if (!networkConfig.allowFileProxy) {
                                updateFileProxyEnabled(true) {}
                            }
                        },
                        isRemovingHost = deletingHostId == detailHost.deviceId,
                        onRemoveHost = { removeOfflineHost(detailHost) },
                        onSaveCustomMapping = { rule, onResult ->
                            scope.launch {
                                var validationError: String? = null
                                val res = mutateAndSaveNetwork(controllerUrl, masterToken) { fresh ->
                                    val updated = BindUriParser.upsertCustomPortMapping(fresh, rule)
                                    updated.getOrElse { err ->
                                        validationError = err.message ?: "保存映射规则失败"
                                        throw err
                                    }
                                }
                                res.onSuccess { (_, pushed) ->
                                    bannerMessage = "已保存映射「${rule.name.ifBlank { rule.listenAddr }}」并生效 (已推送 $pushed 台设备)" to false
                                    onResult(null)
                                }.onFailure { err ->
                                    val msg = validationError ?: UserFacingMessages.failureToChinese(err.message)
                                    onResult(msg)
                                }
                            }
                        },
                        onToggleCustomMapping = { ruleId, enabled ->
                            scope.launch {
                                val res = mutateAndSaveNetwork(controllerUrl, masterToken) { fresh ->
                                    BindUriParser.togglePortMappingEnabled(fresh, ruleId, enabled).getOrThrow()
                                }
                                res.onSuccess { (_, pushed) ->
                                    val label = if (enabled) "已启用端口映射" else "已停用端口映射"
                                    bannerMessage = "$label (已推送 $pushed 台设备)" to false
                                }.onFailure { err ->
                                    bannerMessage = (err.message ?: "切换映射状态失败") to true
                                }
                            }
                        },
                        onDeleteCustomMapping = { ruleId ->
                            scope.launch {
                                val res = mutateAndSaveNetwork(controllerUrl, masterToken) { fresh ->
                                    BindUriParser.deletePortMapping(fresh, ruleId)
                                }
                                res.onSuccess { (_, pushed) ->
                                    bannerMessage = "已删除端口映射规则 (已推送 $pushed 台设备)" to false
                                }.onFailure { err ->
                                    bannerMessage = "删除映射失败：${UserFacingMessages.failureToChinese(err.message)}" to true
                                }
                            }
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
                            networkConfig = networkConfig,
                            status = status,
                            selfDeviceId = selfDeviceId,
                            isBound = bindStore.isBound(),
                            isBoundVerified = isBoundVerified,
                            isSyncing = isSyncing,
                            isThirdPartyVpnActive = isThirdPartyVpnActive,
                            keepaliveState = keepaliveState,
                            onSetupKeepalive = handleQuickKeepaliveSetup,
                            onConfirmKeepalive = confirmKeepaliveCompleted,
                            isTunModeRequested = isTunModeRequested,
                            vpnPermissionNeeded = vpnPermissionNeeded,
                            isVpnRunning = isVpnRunning || status.tunActive,
                            tunDisplayIp = status.tunIp?.takeIf { it.isNotBlank() } ?: activeVpnIp ?: selfVirtualIp,
                            onRequestTunPermission = requestStartTunVpn,
                            activeSunshineHostId = activeSunshineTargetId,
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
                            isPruningOffline = isPruningOffline,
                            onPruneOffline = pruneOfflineDevices,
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
                            bindStore = bindStore,
                            isResumed = isResumed,
                            isThirdPartyVpnActive = isThirdPartyVpnActive,
                            isReconnecting = isReconnecting,
                            forceProxyChannelTick = forceProxyChannelTick,
                            onRetryDirect = { hostId -> triggerReconnectForHost(hostId) },
                            onEnableFileProxy = { onDone -> updateFileProxyEnabled(true, onDone) },
                            onNotify = { msg, err -> bannerMessage = msg to err }
                        )

                        else -> ProfileTab(
                            themeMode = themeMode,
                            onThemeModeChange = onThemeModeChange,
                            controllerUrl = controllerUrl,
                            hasToken = masterToken.isNotBlank(),
                            isBoundVerified = isBoundVerified,
                            deviceId = selfDeviceId,
                            status = status,
                            isTunModeRequested = isTunModeRequested,
                            vpnPermissionNeeded = vpnPermissionNeeded,
                            isVpnRunning = isVpnRunning || status.tunActive,
                            tunDisplayIp = status.tunIp?.takeIf { it.isNotBlank() } ?: activeVpnIp ?: selfVirtualIp,
                            onRequestTunPermission = requestStartTunVpn,
                            enableVpnMode = enableVpnMode,
                            onToggleVpnMode = { checked ->
                                if (checked) {
                                    val prepare = VpnService.prepare(context)
                                    if (prepare != null) {
                                        vpnPrepareLauncher.launch(prepare)
                                    } else {
                                        vpnPermissionNeeded = false
                                        enableVpnMode = true
                                        bindStore.enableVpnMode = true
                                        startVpnWithNetworkConfig(enableFec)
                                    }
                                } else {
                                    enableVpnMode = false
                                    bindStore.enableVpnMode = false
                                    runCatching {
                                        context.startService(
                                            Intent(context, P2pVpnService::class.java).apply {
                                                action = P2pVpnService.ACTION_STOP_VPN
                                            }
                                        )
                                    }.onFailure { err ->
                                        bannerMessage = "停止虚拟网卡服务失败：${err.message ?: err.javaClass.simpleName}" to true
                                    }
                                }
                            },
                            enableFec = enableFec,
                            onToggleFec = { checked ->
                                enableFec = checked
                                bindStore.enableFec = checked
                                if (P2pForegroundService.isEngineActive()) {
                                    startTunnel(null, activeHostId, checked)
                                } else if (enableVpnMode || isVpnRunning) {
                                    startVpnWithNetworkConfig(checked)
                                }
                            },
                            allowFileProxy = networkConfig.allowFileProxy,
                            onToggleFileProxy = { checked -> updateFileProxyEnabled(checked) {} },
                            hasAllFilesPermission = hasAllFilesPermission,
                            sharedRoots = sharedRoots,
                            onOpenStoragePermissionSettings = { openAllFilesAccessSettings(context) },
                            keepaliveState = keepaliveState,
                            isWakeLockHeld = isWakeLockHeld,
                            isWifiLockHeld = isWifiLockHeld,
                            isWifiLockLowLatency = isWifiLockLowLatency,
                            onRequestBatteryExemption = { KeepaliveHelper.requestIgnoreBatteryOptimizations(context) },
                            onRequestNotificationPermission = requestNotificationPermissionOrSettings,
                            onOpenOemBackgroundSettings = { KeepaliveHelper.openOemBackgroundSettings(context) },
                            onConfirmOemBackground = confirmKeepaliveCompleted,
                            isRefreshingMetrics = isRefreshingMetrics,
                            isReconnecting = isReconnecting,
                            onScanBind = {
                                qrBindError = null
                                showQrScanner = true
                            },
                            onManualBind = { showManualBindDialog = true },
                            onDisconnectBind = {
                                stopTunnel()
                                bindStore.clearBind()
                                ControllerClient.clearFallbackUrls()
                                controllerUrl = ""
                                fallbackControllerUrl = null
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
                            onTriggerReconnect = { triggerReconnectForHost(activeHostId.ifBlank { selfDeviceId }) },
                            onRefreshMetrics = {
                                scope.launch {
                                    isRefreshingMetrics = true
                                    try {
                                        withContext(Dispatchers.IO) {
                                            P2pForegroundService.refreshStatus()
                                        }
                                        syncFromController()
                                        if (activeHostId.isNotBlank() && status.isPeerConnected(activeHostId)) {
                                            probeSunshine()
                                        }
                                    } finally {
                                        isRefreshingMetrics = false
                                    }
                                }
                            },
                            activeHostName = hostDevices.firstOrNull { it.deviceId == (transferHostId.ifBlank { activeHostId }) }
                                ?.let { it.name.ifBlank { it.deviceId } } ?: "",
                            defaultHomeDir = bindStore.loadDefaultHomeDir(transferHostId.ifBlank { activeHostId }),
                            onClearDefaultHomeDir = {
                                val target = transferHostId.ifBlank { activeHostId }
                                if (target.isNotBlank()) {
                                    bindStore.clearDefaultHomeDir(target)
                                    bannerMessage = "已重置默认主目录" to false
                                }
                            },
                            availableUpdate = availableUpdate,
                            updateStatusText = updateStatusText,
                            isCheckingUpdate = isCheckingUpdate,
                            onCheckUpdate = { checkAppUpdate(false) },
                            onOpenUpdateDialog = { showUpdateDialog = true }
                        )
                    }
                }
            }
        }
    }

    if (showTransferQueueSheet) {
        TransferQueueSheet(
            transfers = allTransfers,
            onDismiss = { showTransferQueueSheet = false }
        )
    }

    if (showUpdateDialog) {
        availableUpdate?.let { upd ->
            AppUpdateDialog(
                info = upd,
                onDismiss = { showUpdateDialog = false },
                onNotify = { msg, err -> bannerMessage = msg to err }
            )
        }
    }

    moonlightGuideHost?.let { target ->
        var detectedClients by remember(target.deviceId) { mutableStateOf<List<MoonlightClientInfo>>(emptyList()) }
        LaunchedEffect(target.deviceId) {
            detectedClients = withContext(Dispatchers.IO) { detectInstalledMoonlightApps(context) }
        }
        MoonlightAddressDialog(
            hostName = target.name.ifBlank { target.deviceId },
            isDirectConnected = status.isPeerConnected(target.deviceId),
            sunshineReachable = sunshineReachable,
            detectedClient = detectedClients.firstOrNull(),
            keepaliveState = keepaliveState,
            onSetupKeepalive = handleQuickKeepaliveSetup,
            onCopyAddress = {
                clipboard.setText(AnnotatedString("127.0.0.1:47989"))
                bannerMessage = "已复制 127.0.0.1:47989，请在 Moonlight 点右上角「+」手动添加" to false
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

    deepLinkBind?.let { payload ->
        BindConfirmDialog(
            payload = payload,
            boundControllerUrl = controllerUrl,
            boundTokenFingerprint = UserFacingMessages.tokenFingerprint(masterToken),
            hasExistingBind = bindStore.isBound(),
            isVerifying = isVerifyingQr,
            onConfirm = {
                onConsumeDeepLinkBind()
                applyBindPayload(payload)
            },
            onDismiss = { onConsumeDeepLinkBind() }
        )
    }

    if (sharedUris.isNotEmpty()) {
        ShareToDeviceDialog(
            uris = sharedUris,
            hosts = hostDevices,
            defaultHostId = transferHostId.ifBlank { activeHostId },
            status = status,
            controllerUrl = controllerUrl,
            masterToken = masterToken,
            networkConfig = networkConfig,
            bindStore = bindStore,
            onEnableFileProxy = { onDone -> updateFileProxyEnabled(true, onDone) },
            onEnqueued = { targetHostId ->
                transferHostId = targetHostId
                selectedTab = 1
                showTransferQueueSheet = true
                onConsumeSharedUris()
            },
            onNotify = { msg, err -> bannerMessage = msg to err },
            onDismiss = onConsumeSharedUris
        )
    }
}

@Composable
private fun StatusBanner(
    message: String,
    isError: Boolean,
    onDismiss: () -> Unit
) {
    LaunchedEffect(message, isError) {
        if (!isError) {
            delay(3_500L)
            onDismiss()
        }
    }
    Surface(
        color = if (isError) D1DangerSoft else D1CobaltSoft,
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 6.dp),
        shape = RoundedCornerShape(12.dp),
        border = BorderStroke(1.dp, if (isError) D1DangerBorder else D1CobaltBorder)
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

@Composable
private fun ThirdPartyVpnNoticeBanner() {
    Surface(
        color = D1AmberSoft,
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 6.dp),
        shape = RoundedCornerShape(12.dp),
        border = BorderStroke(1.dp, D1AmberBorder)
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            Icon(
                imageVector = Icons.Rounded.WarningAmber,
                contentDescription = null,
                tint = D1Amber,
                modifier = Modifier.size(18.dp)
            )
            Text(
                text = "检测到系统代理运行中，可能影响 P2P 直连打洞，建议分流白名单或临时关闭",
                color = D1Amber,
                fontSize = 12.sp,
                lineHeight = 16.sp,
                fontWeight = FontWeight.Medium,
                modifier = Modifier.weight(1f)
            )
        }
    }
}

@Composable
private fun KeepaliveWarningBanner(
    state: KeepaliveState,
    onSetup: () -> Unit,
    onConfirm: () -> Unit,
    modifier: Modifier = Modifier
) {
    val missingItems = buildList {
        if (!state.effectiveBatteryReady) add("电池优化白名单")
        if (!state.notificationsEnabled) add("前台保活通知")
        if (!state.oemBackgroundConfirmed) add("厂商自启动/后台限制（需手动确认）")
    }
    if (missingItems.isEmpty()) return

    Surface(
        color = D1AmberSoft,
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 6.dp),
        shape = RoundedCornerShape(12.dp),
        border = BorderStroke(1.dp, D1AmberBorder)
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 9.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            Icon(
                imageVector = Icons.Rounded.WarningAmber,
                contentDescription = null,
                tint = D1Amber,
                modifier = Modifier.size(18.dp)
            )
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = "后台保活尚未完全确认，切到 Moonlight 容易被系统断连",
                    color = D1Amber,
                    fontSize = 12.sp,
                    fontWeight = FontWeight.SemiBold,
                    lineHeight = 16.sp
                )
                Text(
                    text = "待开启：${missingItems.joinToString("、")}",
                    color = D1Amber.copy(alpha = 0.88f),
                    fontSize = 11.sp,
                    lineHeight = 14.sp
                )
            }
            Row(
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically
            ) {
                if (state.notificationsEnabled) {
                    Surface(
                        shape = RoundedCornerShape(8.dp),
                        color = D1Card,
                        border = BorderStroke(1.dp, D1Amber),
                        modifier = Modifier.clickable(onClick = onConfirm)
                    ) {
                        Text(
                            text = "我已开启",
                            color = D1Amber,
                            fontSize = 11.sp,
                            fontWeight = FontWeight.SemiBold,
                            modifier = Modifier.padding(horizontal = 9.dp, vertical = 6.dp)
                        )
                    }
                }
                Surface(
                    shape = RoundedCornerShape(8.dp),
                    color = D1Amber,
                    modifier = Modifier.clickable(onClick = onSetup)
                ) {
                    Text(
                        text = "一键设置",
                        color = Color.White,
                        fontSize = 11.sp,
                        fontWeight = FontWeight.SemiBold,
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp)
                    )
                }
            }
        }
    }
}

// ============================================================
// Tab 1 — 设备 (可控设备)
// ============================================================
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun DevicesTab(
    hosts: List<DeviceItem>,
    links: List<LinkItem>,
    networkConfig: NetworkConfig,
    status: P2pStatus,
    selfDeviceId: String,
    isBound: Boolean,
    isBoundVerified: Boolean,
    isSyncing: Boolean,
    isThirdPartyVpnActive: Boolean,
    keepaliveState: KeepaliveState,
    onSetupKeepalive: () -> Unit,
    onConfirmKeepalive: () -> Unit,
    isTunModeRequested: Boolean,
    vpnPermissionNeeded: Boolean,
    isVpnRunning: Boolean,
    tunDisplayIp: String,
    onRequestTunPermission: () -> Unit,
    activeSunshineHostId: String,
    onScanBind: () -> Unit,
    onManualBind: () -> Unit,
    onPasteBind: (BindPayload) -> Unit,
    onRefresh: () -> Unit,
    onSelectHost: (DeviceItem) -> Unit,
    isPruningOffline: Boolean,
    onPruneOffline: () -> Unit,
    onError: (String) -> Unit
) {
    val clipboard = LocalClipboardManager.current
    val onlineHosts = remember(hosts) { hosts.filter { it.online } }
    val offlineHosts = remember(hosts) { hosts.filterNot { it.online } }
    var offlineExpanded by remember { mutableStateOf(false) }
    var showPruneConfirm by remember { mutableStateOf(false) }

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
                IconButton(onClick = onRefresh, enabled = !isSyncing) {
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

        if (isThirdPartyVpnActive) {
            ThirdPartyVpnNoticeBanner()
        }

        if (isBound && !keepaliveState.isFullyConfigured) {
            KeepaliveWarningBanner(
                state = keepaliveState,
                onSetup = onSetupKeepalive,
                onConfirm = onConfirmKeepalive
            )
        }

        if (isBound && (isTunModeRequested || isVpnRunning)) {
            TunVirtualNicBanner(
                isTunModeRequested = isTunModeRequested,
                vpnPermissionNeeded = vpnPermissionNeeded,
                isVpnRunning = isVpnRunning,
                tunDisplayIp = tunDisplayIp,
                tunError = status.tunError,
                onRequestTunPermission = onRequestTunPermission
            )
        }

        PullToRefreshBox(
            isRefreshing = isSyncing,
            onRefresh = onRefresh,
            modifier = Modifier.fillMaxSize()
        ) {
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
                                onError("剪贴板里没有找到有效的绑定口令，请重新复制后再试")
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
                            statusLink = findSelfStatusLink(status, host.deviceId),
                            controllerLink = findSelfControllerLink(links, selfDeviceId, host.deviceId),
                            resolvedVirtualIp = resolveHostVirtualIp(host, networkConfig),
                            isVpnRunning = isVpnRunning,
                            isTunModeRequested = isTunModeRequested,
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
                                .padding(horizontal = 4.dp, vertical = 2.dp),
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Row(
                                modifier = Modifier
                                    .weight(1f)
                                    .clip(RoundedCornerShape(10.dp))
                                    .clickable { offlineExpanded = !offlineExpanded }
                                    .padding(vertical = 6.dp),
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
                            Spacer(Modifier.width(8.dp))
                            Surface(
                                shape = RoundedCornerShape(8.dp),
                                color = D1DangerSoft,
                                border = BorderStroke(1.dp, D1DangerBorder),
                                modifier = Modifier
                                    .clip(RoundedCornerShape(8.dp))
                                    .clickable(enabled = !isPruningOffline) { showPruneConfirm = true }
                            ) {
                                Row(
                                    modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(4.dp)
                                ) {
                                    if (isPruningOffline) {
                                        CircularProgressIndicator(
                                            modifier = Modifier.size(12.dp),
                                            strokeWidth = 1.8.dp,
                                            color = D1Danger
                                        )
                                    } else {
                                        Icon(
                                            imageVector = Icons.Rounded.DeleteOutline,
                                            contentDescription = null,
                                            tint = D1Danger,
                                            modifier = Modifier.size(14.dp)
                                        )
                                    }
                                    Text(
                                        text = if (isPruningOffline) "清除中..." else "清除离线",
                                        fontSize = 11.sp,
                                        fontWeight = FontWeight.SemiBold,
                                        color = D1Danger,
                                        maxLines = 1
                                    )
                                }
                            }
                        }
                    }
                    if (offlineExpanded) {
                        items(offlineHosts, key = { it.deviceId }) { host ->
                            HostCard(
                                host = host,
                                statusLink = findSelfStatusLink(status, host.deviceId),
                                controllerLink = findSelfControllerLink(links, selfDeviceId, host.deviceId),
                                resolvedVirtualIp = resolveHostVirtualIp(host, networkConfig),
                                isVpnRunning = isVpnRunning,
                                isTunModeRequested = isTunModeRequested,
                                isActiveSunshine = host.deviceId == activeSunshineHostId,
                                onClick = { onSelectHost(host) }
                            )
                        }
                    }
                }
            }
            }
        }

        if (showPruneConfirm) {
            val previewNames = offlineHosts.take(3).joinToString("、") {
                it.name.ifBlank { it.deviceId }
            }
            val suffix = if (offlineHosts.size > 3) " 等 ${offlineHosts.size} 台" else ""
            AlertDialog(
                onDismissRequest = {
                    if (!isPruningOffline) {
                        showPruneConfirm = false
                    }
                },
                containerColor = D1Card,
                title = { Text("清除离线设备？", fontWeight = FontWeight.Bold, color = D1InkPrimary) },
                text = {
                    Text(
                        text = "将移除 ${offlineHosts.size} 台离线设备（$previewNames$suffix）。此操作不可撤销。",
                        fontSize = 13.sp,
                        color = D1InkSecondary,
                        lineHeight = 18.sp
                    )
                },
                confirmButton = {
                    TextButton(
                        onClick = {
                            showPruneConfirm = false
                            onPruneOffline()
                        },
                        enabled = !isPruningOffline
                    ) {
                        Text("确认清除", color = D1Danger, fontWeight = FontWeight.SemiBold)
                    }
                },
                dismissButton = {
                    TextButton(
                        onClick = { showPruneConfirm = false },
                        enabled = !isPruningOffline
                    ) {
                        Text("取消", color = D1InkSecondary)
                    }
                }
            )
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
                text = "扫描控制台配对二维码，一键同步主机并建立零中继直连。",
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
    statusLink: StatusLink?,
    controllerLink: LinkItem?,
    resolvedVirtualIp: String?,
    isVpnRunning: Boolean,
    isTunModeRequested: Boolean,
    isActiveSunshine: Boolean,
    onClick: () -> Unit
) {
    val badge = resolveHostLinkDisplay(host.online, statusLink, controllerLink)
    val badgeBg = when (badge.tone) {
        BadgeTone.GREEN -> D1GreenSoft
        BadgeTone.AMBER -> D1AmberSoft
        BadgeTone.BLUE_MUTED -> D1CobaltSoft
        BadgeTone.MUTED -> D1SlateSoft
    }
    val badgeFg = when (badge.tone) {
        BadgeTone.GREEN -> D1Green
        BadgeTone.AMBER -> D1Amber
        BadgeTone.BLUE_MUTED -> D1Cobalt
        BadgeTone.MUTED -> D1InkMuted
    }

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
                            Brush.linearGradient(listOf(Color(0xFF94A3B8), D1Border))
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
                Surface(
                    shape = RoundedCornerShape(999.dp),
                    color = badgeBg
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(5.dp)
                    ) {
                        if (badge.isPunching) {
                            CircularProgressIndicator(
                                modifier = Modifier.size(10.dp),
                                strokeWidth = 1.5.dp,
                                color = badgeFg
                            )
                        } else {
                            Box(
                                modifier = Modifier
                                    .size(6.dp)
                                    .clip(CircleShape)
                                    .background(badgeFg)
                            )
                        }
                        Text(
                            text = badge.label,
                            fontSize = 11.sp,
                            color = badgeFg,
                            fontWeight = FontWeight.SemiBold,
                            style = TnumStyle,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis
                        )
                    }
                }
                if (!badge.isConnected && (badge.isPunching || badge.phaseDetail.isNotBlank() || badge.attemptCount > 0)) {
                    val attemptText = if (badge.attemptCount > 0) "第 ${badge.attemptCount} 次" else ""
                    val detailLine = listOf(attemptText, badge.phaseDetail).filter { it.isNotBlank() }.joinToString(" · ")
                    Text(
                        text = detailLine,
                        fontSize = 11.sp,
                        color = if (badge.isPunching) D1Amber else D1Danger,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                        style = TnumStyle
                    )
                }
                Text(
                    text = host.os.replaceFirstChar { it.uppercase() } +
                        (if (resolvedVirtualIp != null && (isVpnRunning || isTunModeRequested || !host.virtualIp.isNullOrBlank())) " · $resolvedVirtualIp" else "") +
                        (if (host.natType.isNotBlank()) " · ${UserFacingMessages.natTypeLabel(host.natType)}" else ""),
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
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun HostDetailScreen(
    host: DeviceItem,
    selfDeviceId: String,
    controllerLink: LinkItem?,
    networkConfig: NetworkConfig,
    status: P2pStatus,
    isTunModeRequested: Boolean,
    isVpnRunning: Boolean,
    sunshineReachable: Boolean?,
    isProbingSunshine: Boolean,
    isSwitchingHost: Boolean,
    isReconnecting: Boolean,
    isThirdPartyVpnActive: Boolean,
    keepaliveState: KeepaliveState,
    onSetupKeepalive: () -> Unit,
    onConfirmKeepalive: () -> Unit,
    isActiveSunshine: Boolean,
    activeSunshineTargetName: String,
    onBack: () -> Unit,
    onLaunchMoonlight: () -> Unit,
    onOpenMoonlightOnly: () -> Unit,
    onCopyLocalAddress: () -> Unit,
    onRetryDirect: () -> Unit,
    onProbeSunshine: () -> Unit,
    onOpenFiles: () -> Unit,
    onSwitchToProxyFiles: () -> Unit,
    isRemovingHost: Boolean,
    onRemoveHost: () -> Unit,
    onSaveCustomMapping: (PortMappingRule, (String?) -> Unit) -> Unit,
    onToggleCustomMapping: (String, Boolean) -> Unit,
    onDeleteCustomMapping: (String) -> Unit,
    onPowerFeedback: (String, Boolean) -> Unit
) {
    val context = LocalContext.current
    val clipboard = LocalClipboardManager.current
    val lifecycleOwner = LocalLifecycleOwner.current
    val scope = rememberCoroutineScope()
    var showPortsDialog by remember { mutableStateOf(false) }
    var editingMappingRule by remember { mutableStateOf<PortMappingRule?>(null) }
    var showMappingEditorDialog by remember { mutableStateOf(false) }
    var pendingPowerAction by remember { mutableStateOf<String?>(null) }
    var detectedMoonlights by remember { mutableStateOf<List<MoonlightClientInfo>>(emptyList()) }
    var pendingSunshineSwitch by remember(host.deviceId) { mutableStateOf(false) }
    var showRemoveDialog by remember(host.deviceId) { mutableStateOf(false) }
    var showMoreSheet by remember(host.deviceId) { mutableStateOf(false) }
    var showPairingHelp by remember(host.deviceId) { mutableStateOf(false) }

    LaunchedEffect(host.deviceId) {
        detectedMoonlights = withContext(Dispatchers.IO) { detectInstalledMoonlightApps(context) }
    }

    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_RESUME) {
                scope.launch {
                    detectedMoonlights = withContext(Dispatchers.IO) { detectInstalledMoonlightApps(context) }
                }
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }

    val statusLink = findSelfStatusLink(status, host.deviceId)
    val badge = resolveHostLinkDisplay(host.online, statusLink, controllerLink)
    val isDirectConnected = badge.isConnected
    val resolvedVirtualIp = remember(host.deviceId, host.virtualIp, networkConfig.members) {
        resolveHostVirtualIp(host, networkConfig)
    }
    val hostRules = remember(networkConfig, host.deviceId, selfDeviceId) {
        networkConfig.portMappings.filter {
            it.targetDeviceId == host.deviceId &&
                it.enabled &&
                (it.sourceDeviceId == selfDeviceId || it.sourceDeviceId.isBlank())
        }
    }
    val allHostMappings = remember(networkConfig, host.deviceId, selfDeviceId) {
        networkConfig.portMappings.filter {
            it.targetDeviceId == host.deviceId &&
                (it.sourceDeviceId == selfDeviceId || it.sourceDeviceId.isBlank())
        }
    }
    val primaryClient = detectedMoonlights.firstOrNull()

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
                color = if (host.online) D1GreenSoft else D1SlateSoft,
                modifier = Modifier.padding(end = 4.dp)
            ) {
                Text(
                    text = if (host.online) "● 在线" else "● 离线",
                    color = if (host.online) D1Green else D1InkMuted,
                    fontSize = 11.sp,
                    fontWeight = FontWeight.SemiBold,
                    modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp)
                )
            }
            IconButton(onClick = { showMoreSheet = true }) {
                Icon(
                    imageVector = Icons.Rounded.MoreHoriz,
                    contentDescription = "更多操作",
                    tint = D1InkPrimary
                )
            }
        }

        if (isThirdPartyVpnActive) {
            ThirdPartyVpnNoticeBanner()
        }

        if (!keepaliveState.isFullyConfigured) {
            KeepaliveWarningBanner(
                state = keepaliveState,
                onSetup = onSetupKeepalive,
                onConfirm = onConfirmKeepalive
            )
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
                            if (badge.isPunching) {
                                CircularProgressIndicator(
                                    modifier = Modifier.size(10.dp),
                                    strokeWidth = 1.5.dp,
                                    color = Color(0xFFFBBF24)
                                )
                            } else {
                                Box(
                                    modifier = Modifier
                                        .size(7.dp)
                                        .clip(CircleShape)
                                        .background(
                                            when {
                                                badge.isConnected -> Color(0xFF4ADE80)
                                                host.online -> Color(0xFF93C5FD)
                                                else -> D1Border
                                            }
                                        )
                                )
                            }
                            Text(
                                text = badge.label,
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
                val statusAccent = when (badge.tone) {
                    BadgeTone.GREEN -> D1Green
                    BadgeTone.AMBER -> D1Amber
                    BadgeTone.BLUE_MUTED -> D1Cobalt
                    BadgeTone.MUTED -> D1InkMuted
                }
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
                            if (badge.isPunching) {
                                CircularProgressIndicator(
                                    modifier = Modifier.size(14.dp),
                                    strokeWidth = 2.dp,
                                    color = D1Amber
                                )
                            } else {
                                Box(
                                    modifier = Modifier
                                        .size(8.dp)
                                        .clip(CircleShape)
                                        .background(statusAccent)
                                )
                            }
                            Column(modifier = Modifier.weight(1f)) {
                                Text(
                                    text = badge.label,
                                    fontSize = 13.sp,
                                    fontWeight = FontWeight.SemiBold,
                                    color = statusAccent,
                                    style = TnumStyle
                                )
                                if (!badge.isConnected && (badge.isPunching || badge.phaseDetail.isNotBlank() || badge.attemptCount > 0)) {
                                    val attemptText = if (badge.attemptCount > 0) "第 ${badge.attemptCount} 次探测" else ""
                                    val sub = listOf(attemptText, badge.phaseDetail).filter { it.isNotBlank() }.joinToString(" · ")
                                    Text(
                                        text = sub,
                                        fontSize = 11.sp,
                                        color = if (badge.isPunching) D1InkSecondary else D1Danger,
                                        style = TnumStyle
                                    )
                                }
                            }
                            if (!isDirectConnected) {
                                OutlinedButton(
                                    onClick = onRetryDirect,
                                    enabled = !isReconnecting && host.online,
                                    shape = RoundedCornerShape(10.dp),
                                    border = BorderStroke(1.dp, D1Border),
                                    contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp)
                                ) {
                                    if (isReconnecting) {
                                        CircularProgressIndicator(
                                            modifier = Modifier.size(12.dp),
                                            strokeWidth = 1.8.dp,
                                            color = D1Cobalt
                                        )
                                        Spacer(Modifier.width(4.dp))
                                    }
                                    Text(
                                        text = if (isReconnecting) "重连中..." else "立即重连",
                                        fontSize = 11.sp,
                                        color = D1Cobalt
                                    )
                                }
                            } else {
                                TextButton(
                                    onClick = onProbeSunshine,
                                    enabled = !isProbingSunshine,
                                    contentPadding = PaddingValues(horizontal = 6.dp, vertical = 2.dp)
                                ) {
                                    if (isProbingSunshine) {
                                        CircularProgressIndicator(
                                            modifier = Modifier.size(12.dp),
                                            strokeWidth = 1.8.dp,
                                            color = D1Cobalt
                                        )
                                        Spacer(Modifier.width(4.dp))
                                    }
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
                                    isDirectConnected && sunshineReachable == true -> D1GreenBorder
                                    isDirectConnected && sunshineReachable == false -> D1AmberBorder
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

            // Plain-Language Connection Diagnostics Card (shown when host is online but P2P direct is not ready)
            if (host.online && !isDirectConnected) {
                item {
                    PlainConnectionDiagnosticsCard(
                        hostName = host.name.ifBlank { host.deviceId },
                        phaseDetail = badge.phaseDetail,
                        natType = host.natType,
                        isThirdPartyVpnActive = isThirdPartyVpnActive,
                        isPunching = badge.isPunching,
                        isReconnecting = isReconnecting,
                        allowFileProxy = networkConfig.allowFileProxy,
                        onRetryDirect = onRetryDirect,
                        onSwitchToProxyFiles = onSwitchToProxyFiles
                    )
                }
            }

            // Single Primary Moonlight CTA
            item {
                Button(
                    onClick = {
                        if (!isActiveSunshine && activeSunshineTargetName.isNotBlank()) {
                            pendingSunshineSwitch = true
                        } else {
                            onLaunchMoonlight()
                        }
                    },
                    enabled = host.online && !isSwitchingHost,
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(52.dp),
                    shape = RoundedCornerShape(14.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = D1Cobalt,
                        disabledContainerColor = D1Border
                    )
                ) {
                    if (isSwitchingHost) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(18.dp),
                            strokeWidth = 2.dp,
                            color = Color.White
                        )
                    } else {
                        Icon(
                            imageVector = Icons.Rounded.PlayArrow,
                            contentDescription = null,
                            modifier = Modifier.size(22.dp)
                        )
                    }
                    Spacer(Modifier.width(8.dp))
                    Text(
                        text = when {
                            isSwitchingHost -> "正在准备连接..."
                            isActiveSunshine -> "打开 Moonlight"
                            else -> "切换并打开"
                        },
                        fontSize = 15.sp,
                        fontWeight = FontWeight.SemiBold
                    )
                }
            }

            // Collapsible First-Time Pairing Help (127.0.0.1:47989 + client detection)
            item {
                D1SurfaceCard {
                    Column(modifier = Modifier.fillMaxWidth()) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .clickable { showPairingHelp = !showPairingHelp }
                                .padding(horizontal = 14.dp, vertical = 12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            Text(
                                text = "首次配对帮助",
                                fontSize = 13.sp,
                                fontWeight = FontWeight.SemiBold,
                                color = D1InkPrimary,
                                modifier = Modifier.weight(1f)
                            )
                            Text(
                                text = "127.0.0.1:47989",
                                fontSize = 12.sp,
                                fontFamily = FontFamily.Monospace,
                                color = D1InkSecondary,
                                style = TnumStyle
                            )
                            Icon(
                                imageVector = if (showPairingHelp) Icons.Rounded.ExpandLess else Icons.Rounded.ExpandMore,
                                contentDescription = null,
                                tint = D1InkSecondary,
                                modifier = Modifier.size(18.dp)
                            )
                        }
                        AnimatedVisibility(visible = showPairingHelp) {
                            Column(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(start = 14.dp, end = 14.dp, bottom = 14.dp),
                                verticalArrangement = Arrangement.spacedBy(10.dp)
                            ) {
                                HorizontalDivider(color = D1Border, thickness = 0.5.dp)
                                Surface(
                                    shape = RoundedCornerShape(10.dp),
                                    color = if (primaryClient != null) D1GreenSoft else D1AmberSoft,
                                    border = BorderStroke(
                                        1.dp,
                                        if (primaryClient != null) D1GreenBorder else D1AmberBorder
                                    ),
                                    modifier = Modifier.fillMaxWidth()
                                ) {
                                    Row(
                                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 7.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(6.dp)
                                    ) {
                                        Icon(
                                            imageVector = if (primaryClient != null) Icons.Rounded.CheckCircle else Icons.Rounded.WarningAmber,
                                            contentDescription = null,
                                            tint = if (primaryClient != null) D1Green else D1Amber,
                                            modifier = Modifier.size(15.dp)
                                        )
                                        Text(
                                            text = if (primaryClient != null) {
                                                val extra = if (detectedMoonlights.size > 1) " 等 ${detectedMoonlights.size} 个客户端" else ""
                                                "已检测到客户端：${primaryClient.appLabel}$extra"
                                            } else {
                                                "未检测到 Moonlight / Artemis，请先安装串流客户端"
                                            },
                                            fontSize = 11.sp,
                                            fontWeight = FontWeight.Medium,
                                            color = if (primaryClient != null) D1Green else D1Amber,
                                            maxLines = 2,
                                            overflow = TextOverflow.Ellipsis
                                        )
                                    }
                                }
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                    verticalAlignment = Alignment.CenterVertically
                                ) {
                                    OutlinedButton(
                                        onClick = onCopyLocalAddress,
                                        modifier = Modifier.weight(1f),
                                        shape = RoundedCornerShape(10.dp),
                                        border = BorderStroke(1.dp, D1Border)
                                    ) {
                                        Icon(
                                            imageVector = Icons.Rounded.ContentCopy,
                                            contentDescription = null,
                                            tint = D1Cobalt,
                                            modifier = Modifier.size(15.dp)
                                        )
                                        Spacer(Modifier.width(6.dp))
                                        Text("复制连接地址", fontSize = 12.sp, color = D1InkPrimary, fontWeight = FontWeight.SemiBold)
                                    }
                                    TextButton(
                                        onClick = onOpenMoonlightOnly,
                                        enabled = !isSwitchingHost
                                    ) {
                                        Text("直接启动", fontSize = 12.sp, color = D1Cobalt, fontWeight = FontWeight.SemiBold)
                                    }
                                }
                                Text(
                                    text = "在 Moonlight 点右上角「+」手动添加 127.0.0.1:47989，首次配对时在电脑 Sunshine 输入 4 位 PIN 码即可。",
                                    fontSize = 11.sp,
                                    color = D1InkSecondary,
                                    lineHeight = 16.sp
                                )
                            }
                        }
                    }
                }
            }

            // Clean 2-Item Primary Quick Actions (Power / Mappings / Diagnostics live in ··· More Sheet)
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
                            icon = Icons.Rounded.MoreHoriz,
                            label = "更多控制",
                            tint = D1Slate,
                            bg = D1SlateSoft,
                            onClick = { showMoreSheet = true }
                        )
                    }
                }
            }

            if (!host.online) {
                item {
                    OutlinedButton(
                        onClick = { showRemoveDialog = true },
                        enabled = !isRemovingHost,
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(48.dp),
                        shape = RoundedCornerShape(14.dp),
                        border = BorderStroke(1.dp, D1DangerBorder),
                        colors = ButtonDefaults.outlinedButtonColors(
                            containerColor = D1DangerSoft,
                            contentColor = D1Danger
                        )
                    ) {
                        if (isRemovingHost) {
                            CircularProgressIndicator(
                                modifier = Modifier.size(16.dp),
                                strokeWidth = 2.dp,
                                color = D1Danger
                            )
                        } else {
                            Icon(
                                imageVector = Icons.Rounded.DeleteOutline,
                                contentDescription = null,
                                modifier = Modifier.size(18.dp)
                            )
                        }
                        Spacer(Modifier.width(8.dp))
                        Text(
                            text = if (isRemovingHost) "正在移除..." else "移除设备",
                            fontSize = 14.sp,
                            fontWeight = FontWeight.SemiBold
                        )
                    }
                }
            }
        }
    }

    if (showMoreSheet) {
        ModalBottomSheet(
            onDismissRequest = { showMoreSheet = false },
            sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
            containerColor = D1Card
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 16.dp, vertical = 8.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp)
            ) {
                Text(
                    text = "更多操作与诊断",
                    fontSize = 16.sp,
                    fontWeight = FontWeight.Bold,
                    color = D1InkPrimary,
                    modifier = Modifier.padding(horizontal = 2.dp)
                )
                D1SurfaceCard {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(vertical = 12.dp, horizontal = 8.dp),
                        horizontalArrangement = Arrangement.SpaceEvenly
                    ) {
                        QuickToolButton(
                            icon = Icons.Rounded.Lan,
                            label = "端口规则",
                            tint = D1Green,
                            bg = D1GreenSoft,
                            onClick = {
                                showMoreSheet = false
                                showPortsDialog = true
                            }
                        )
                        QuickToolButton(
                            icon = Icons.Rounded.RestartAlt,
                            label = "远程重启",
                            tint = D1Amber,
                            bg = D1AmberSoft,
                            onClick = {
                                showMoreSheet = false
                                pendingPowerAction = "reboot"
                            }
                        )
                        QuickToolButton(
                            icon = Icons.Rounded.PowerSettingsNew,
                            label = "远程关机",
                            tint = D1Danger,
                            bg = D1DangerSoft,
                            onClick = {
                                showMoreSheet = false
                                pendingPowerAction = "shutdown"
                            }
                        )
                    }
                }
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
                            Text(
                                text = "自定义端口映射",
                                fontSize = 14.sp,
                                fontWeight = FontWeight.SemiBold,
                                color = D1InkPrimary,
                                modifier = Modifier.weight(1f)
                            )
                            Surface(
                                shape = RoundedCornerShape(999.dp),
                                color = D1CobaltSoft
                            ) {
                                Text(
                                    text = "${allHostMappings.count { it.enabled }}/${allHostMappings.size}",
                                    color = D1Cobalt,
                                    fontSize = 11.sp,
                                    fontWeight = FontWeight.SemiBold,
                                    style = TnumStyle,
                                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp)
                                )
                            }
                            Surface(
                                shape = RoundedCornerShape(10.dp),
                                color = D1Cobalt,
                                modifier = Modifier.clickable {
                                    editingMappingRule = null
                                    showMappingEditorDialog = true
                                }
                            ) {
                                Row(
                                    modifier = Modifier.padding(horizontal = 10.dp, vertical = 5.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(3.dp)
                                ) {
                                    Icon(
                                        imageVector = Icons.Rounded.Add,
                                        contentDescription = "添加映射",
                                        tint = Color.White,
                                        modifier = Modifier.size(14.dp)
                                    )
                                    Text(
                                        text = "添加映射",
                                        color = Color.White,
                                        fontSize = 11.sp,
                                        fontWeight = FontWeight.SemiBold
                                    )
                                }
                            }
                        }

                        if (allHostMappings.isEmpty()) {
                            Text(
                                text = "暂无端口映射规则，点击「+ 添加映射」可将远端服务端口映射到本机 127.0.0.1。",
                                fontSize = 12.sp,
                                color = D1InkSecondary,
                                lineHeight = 17.sp
                            )
                        } else {
                            allHostMappings.forEachIndexed { idx, rule ->
                                if (idx > 0) {
                                    HorizontalDivider(color = D1Border, thickness = 0.5.dp)
                                }
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                                ) {
                                    Column(
                                        modifier = Modifier.weight(1f),
                                        verticalArrangement = Arrangement.spacedBy(3.dp)
                                    ) {
                                        Row(
                                            verticalAlignment = Alignment.CenterVertically,
                                            horizontalArrangement = Arrangement.spacedBy(6.dp)
                                        ) {
                                            val isUdp = rule.proto.equals("udp", ignoreCase = true)
                                            Surface(
                                                shape = RoundedCornerShape(6.dp),
                                                color = if (isUdp) D1VioletSoft else D1CobaltSoft
                                            ) {
                                                Text(
                                                    text = rule.proto.uppercase(Locale.US),
                                                    color = if (isUdp) D1Violet else D1Cobalt,
                                                    fontSize = 10.sp,
                                                    fontWeight = FontWeight.Bold,
                                                    modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp)
                                                )
                                            }
                                            Text(
                                                text = rule.name.ifBlank { "${rule.proto.uppercase(Locale.US)} ${rule.listenAddr.substringAfterLast(':')}" },
                                                fontSize = 13.sp,
                                                fontWeight = FontWeight.SemiBold,
                                                color = if (rule.enabled) D1InkPrimary else D1InkMuted,
                                                maxLines = 1,
                                                overflow = TextOverflow.Ellipsis
                                            )
                                        }
                                        Text(
                                            text = "${rule.listenAddr} → ${rule.targetAddr}",
                                            fontSize = 11.sp,
                                            fontFamily = FontFamily.Monospace,
                                            color = if (rule.enabled) D1InkSecondary else D1InkMuted,
                                            style = TnumStyle,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis
                                        )
                                    }
                                    IconButton(
                                        onClick = {
                                            clipboard.setText(AnnotatedString(rule.listenAddr))
                                            onPowerFeedback("已复制本机地址 ${rule.listenAddr}", false)
                                        },
                                        modifier = Modifier.size(30.dp)
                                    ) {
                                        Icon(
                                            imageVector = Icons.Rounded.ContentCopy,
                                            contentDescription = "复制本机地址",
                                            tint = D1InkSecondary,
                                            modifier = Modifier.size(16.dp)
                                        )
                                    }
                                    IconButton(
                                        onClick = {
                                            editingMappingRule = rule
                                            showMappingEditorDialog = true
                                        },
                                        modifier = Modifier.size(30.dp)
                                    ) {
                                        Icon(
                                            imageVector = Icons.Rounded.Edit,
                                            contentDescription = "编辑映射",
                                            tint = D1Cobalt,
                                            modifier = Modifier.size(16.dp)
                                        )
                                    }
                                    IconButton(
                                        onClick = { onDeleteCustomMapping(rule.id) },
                                        modifier = Modifier.size(30.dp)
                                    ) {
                                        Icon(
                                            imageVector = Icons.Rounded.DeleteOutline,
                                            contentDescription = "删除映射",
                                            tint = D1Danger,
                                            modifier = Modifier.size(16.dp)
                                        )
                                    }
                                    Switch(
                                        checked = rule.enabled,
                                        onCheckedChange = { checked -> onToggleCustomMapping(rule.id, checked) },
                                        colors = SwitchDefaults.colors(
                                            checkedThumbColor = Color.White,
                                            checkedTrackColor = D1Cobalt,
                                            uncheckedThumbColor = Color.White,
                                            uncheckedTrackColor = D1Border
                                        )
                                    )
                                }
                            }
                        }
                    }
                }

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
                        MetricRow("NAT 类型", UserFacingMessages.natTypeLabel(host.natType))
                        MetricRow("IPv6 候选", host.bestIpv6 ?: "未探测")
                        MetricRow("IPv4 候选", host.bestIpv4 ?: "未探测")
                        MetricRow(
                            "虚拟 IP",
                            if (isVpnRunning || isTunModeRequested || !host.virtualIp.isNullOrBlank()) {
                                resolvedVirtualIp ?: "等待分配"
                            } else {
                                "免 VPN 模式"
                            }
                        )
                        MetricRow("生效映射规则", "${hostRules.size} 条")
                    }
                }

                Spacer(Modifier.height(20.dp))
            }
        }
    }

    if (showMappingEditorDialog) {
        CustomPortMappingDialog(
            initialRule = editingMappingRule,
            sourceDeviceId = selfDeviceId,
            targetDeviceId = host.deviceId,
            onDismiss = { showMappingEditorDialog = false },
            onSave = { rule, onResult ->
                onSaveCustomMapping(rule) { err ->
                    if (err == null) {
                        showMappingEditorDialog = false
                    }
                    onResult(err)
                }
            }
        )
    }

    if (showPortsDialog) {
        AlertDialog(
            onDismissRequest = { showPortsDialog = false },
            containerColor = D1Card,
            title = { Text("端口映射 (${hostRules.size})", fontWeight = FontWeight.Bold) },
            text = {
                if (hostRules.isEmpty()) {
                    Text(
                        "当前没有指向该主机的自定义规则。点击「启动 Moonlight」会自动下发 9 条 Sunshine 预设规则。",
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

    if (pendingSunshineSwitch) {
        val targetName = host.name.ifBlank { host.deviceId }
        AlertDialog(
            onDismissRequest = { pendingSunshineSwitch = false },
            containerColor = D1Card,
            title = { Text("切换 Sunshine 串流目标？", fontWeight = FontWeight.Bold, color = D1InkPrimary) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = "当前串流主机是「$activeSunshineTargetName」。切换后，9 个 Sunshine 端口会全部改指向「$targetName」，正在进行的 Moonlight 会话将断开。",
                        fontSize = 13.sp,
                        color = D1InkSecondary,
                        lineHeight = 18.sp
                    )
                    Text(
                        text = "只有点击下方「切换并启动」后才会修改全局映射规则。",
                        fontSize = 11.sp,
                        color = D1InkSecondary
                    )
                }
            },
            confirmButton = {
                Button(
                    onClick = {
                        pendingSunshineSwitch = false
                        onLaunchMoonlight()
                    },
                    colors = ButtonDefaults.buttonColors(containerColor = D1Cobalt)
                ) {
                    Text("切换并启动")
                }
            },
            dismissButton = {
                TextButton(onClick = { pendingSunshineSwitch = false }) {
                    Text("取消", color = D1InkSecondary)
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
                        text = "确定向「${host.name}」发送$label 指令吗？请先保存远端正在处理的重要工作。",
                        fontSize = 13.sp,
                        color = D1InkSecondary
                    )
                    Text(
                        text = "执行时间：Windows 约 5 秒后执行；Linux 会在下一分钟执行。发送后无法在手机上撤销。",
                        fontSize = 11.sp,
                        color = D1InkSecondary,
                        lineHeight = 16.sp
                    )
                    Surface(
                        color = D1AmberSoft,
                        shape = RoundedCornerShape(10.dp),
                        border = BorderStroke(1.dp, D1AmberBorder)
                    ) {
                        Text(
                            text = "演练模式提示：电脑端若开启了演练模式，指令只会被记录、不会真的执行。手机暂时无法提前读取该开关；若不确定，请先在电脑托盘中确认。",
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
                                        val message = UserFacingMessages.describePowerResult(label, parsed)
                                        onPowerFeedback(message.text, message.isError)
                                    } else {
                                        onPowerFeedback(
                                            "未收到$label 指令的有效回执。下一步：请确认电脑端 Agent 在线后重试。",
                                            true
                                        )
                                    }
                                }
                            }
                        }
                    },
                    colors = ButtonDefaults.buttonColors(containerColor = if (action == "reboot") D1Amber else D1Danger)
                ) {
                    Text("确认发送$label 指令")
                }
            },
            dismissButton = {
                TextButton(onClick = { pendingPowerAction = null }) {
                    Text("取消", color = D1InkSecondary)
                }
            }
        )
    }

    if (showRemoveDialog) {
        AlertDialog(
            onDismissRequest = {
                if (!isRemovingHost) {
                    showRemoveDialog = false
                }
            },
            containerColor = D1Card,
            title = { Text("移除离线设备？", fontWeight = FontWeight.Bold, color = D1InkPrimary) },
            text = {
                Text(
                    text = "确定从控制中心移除设备「${host.name.ifBlank { host.deviceId }}」吗？此操作不可撤销。",
                    fontSize = 13.sp,
                    color = D1InkSecondary,
                    lineHeight = 18.sp
                )
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        showRemoveDialog = false
                        onRemoveHost()
                    },
                    enabled = !isRemovingHost
                ) {
                    Text("确认移除", color = D1Danger, fontWeight = FontWeight.SemiBold)
                }
            },
            dismissButton = {
                TextButton(
                    onClick = { showRemoveDialog = false },
                    enabled = !isRemovingHost
                ) {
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
// Tab 2 — 传输 (文件传输 · 双页文件管理器 + 直连/应急代理双通道)
// ============================================================
private fun formatLiveTransferStatusLine(rec: TransferRecord, nowMs: Long): String {
    if (rec.status == TransferStatus.RUNNING) {
        val parts = mutableListOf<String>()
        if (rec.progressPct != null) {
            parts.add("${rec.progressPct}%")
        } else {
            parts.add(rec.status)
        }
        if (rec.speedText.isNotBlank()) {
            parts.add(rec.speedText)
        }
        val elapsedMs = (nowMs - rec.startedAtMs).coerceAtLeast(0L)
        parts.add("已用 ${TransferManager.formatDurationShort(elapsedMs)}")
        val etaMs = TransferManager.computeEtaMs(rec.bytesDone, rec.totalBytes, rec.speedBytesPerSec)
        if (etaMs != null) {
            parts.add("剩余 ~${TransferManager.formatDurationShort(etaMs)}")
        }
        return parts.joinToString(" · ")
    }
    return if (rec.detail.isNotBlank()) {
        if (rec.status == TransferStatus.COMPLETED && rec.detail.startsWith("已完成")) {
            rec.detail
        } else {
            "${rec.status} · ${rec.detail}"
        }
    } else {
        rec.status
    }
}

@Composable
private fun GlobalTransferBar(
    transfers: List<TransferRecord>,
    onOpenSheet: () -> Unit,
    onDismissOrClear: () -> Unit
) {
    val primary = transfers.firstOrNull { it.status == TransferStatus.RUNNING }
        ?: transfers.firstOrNull { it.status == TransferStatus.QUEUED }
        ?: transfers.firstOrNull { it.status == TransferStatus.PAUSED }
        ?: transfers.firstOrNull()
        ?: return
    val hasRunning = transfers.any { it.status == TransferStatus.RUNNING }
    var nowTickMs by remember { mutableStateOf(System.currentTimeMillis()) }
    LaunchedEffect(hasRunning) {
        if (hasRunning) {
            while (true) {
                nowTickMs = System.currentTimeMillis()
                delay(1_000L)
            }
        }
    }
    val activeCount = transfers.count {
        it.status == TransferStatus.RUNNING ||
            it.status == TransferStatus.QUEUED ||
            it.status == TransferStatus.PAUSED
    }
    val accent = when (primary.status) {
        TransferStatus.COMPLETED -> D1Green
        TransferStatus.FAILED -> D1Danger
        TransferStatus.PAUSED -> D1Amber
        TransferStatus.CANCELED -> D1InkMuted
        else -> D1Cobalt
    }
    val softBg = when (primary.status) {
        TransferStatus.COMPLETED -> D1GreenSoft
        TransferStatus.FAILED -> D1DangerSoft
        TransferStatus.PAUSED -> D1AmberSoft
        TransferStatus.CANCELED -> D1SlateSoft
        else -> D1CobaltSoft
    }

    Surface(
        color = D1Card,
        shadowElevation = 2.dp,
        border = BorderStroke(0.75.dp, D1Border),
        shape = RoundedCornerShape(12.dp),
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 12.dp, vertical = 6.dp)
            .clickable(onClick = onOpenSheet)
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(start = 10.dp, end = 4.dp, top = 7.dp, bottom = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                Surface(
                    shape = CircleShape,
                    color = softBg,
                    modifier = Modifier.size(28.dp)
                ) {
                    Box(contentAlignment = Alignment.Center) {
                        Icon(
                            imageVector = if (primary.direction == "up") {
                                Icons.Rounded.ArrowUpward
                            } else {
                                Icons.Rounded.ArrowDownward
                            },
                            contentDescription = null,
                            tint = accent,
                            modifier = Modifier.size(16.dp)
                        )
                    }
                }
                Column(modifier = Modifier.weight(1f)) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp)
                    ) {
                        Text(
                            text = primary.fileName,
                            fontSize = 12.sp,
                            fontWeight = FontWeight.SemiBold,
                            color = D1InkPrimary,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f, fill = false)
                        )
                        if (activeCount > 1) {
                            Surface(
                                shape = RoundedCornerShape(999.dp),
                                color = D1CobaltSoft
                            ) {
                                Text(
                                    text = "+${activeCount - 1}",
                                    fontSize = 9.sp,
                                    fontWeight = FontWeight.SemiBold,
                                    color = D1Cobalt,
                                    style = TnumStyle,
                                    modifier = Modifier.padding(horizontal = 5.dp, vertical = 1.dp)
                                )
                            }
                        }
                    }
                    val statusSummary = formatLiveTransferStatusLine(primary, nowTickMs)
                    Text(
                        text = statusSummary,
                        fontSize = 10.sp,
                        color = accent,
                        style = TnumStyle,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis
                    )
                }

                // Inline controls
                when {
                    primary.canPause -> {
                        IconButton(
                            onClick = { TransferManager.pause(primary.id) },
                            modifier = Modifier.size(30.dp)
                        ) {
                            Icon(
                                imageVector = Icons.Rounded.Pause,
                                contentDescription = "暂停",
                                tint = D1Cobalt,
                                modifier = Modifier.size(18.dp)
                            )
                        }
                        IconButton(
                            onClick = { TransferManager.cancel(primary.id) },
                            modifier = Modifier.size(30.dp)
                        ) {
                            Icon(
                                imageVector = Icons.Rounded.Close,
                                contentDescription = "取消",
                                tint = D1Danger,
                                modifier = Modifier.size(17.dp)
                            )
                        }
                    }
                    primary.canResume -> {
                        IconButton(
                            onClick = { TransferManager.resume(primary.id) },
                            modifier = Modifier.size(30.dp)
                        ) {
                            Icon(
                                imageVector = Icons.Rounded.PlayArrow,
                                contentDescription = "继续",
                                tint = D1Cobalt,
                                modifier = Modifier.size(19.dp)
                            )
                        }
                        IconButton(
                            onClick = { TransferManager.cancel(primary.id) },
                            modifier = Modifier.size(30.dp)
                        ) {
                            Icon(
                                imageVector = Icons.Rounded.Close,
                                contentDescription = "取消",
                                tint = D1Danger,
                                modifier = Modifier.size(17.dp)
                            )
                        }
                    }
                    primary.canRetry && TransferManager.hasRunner(primary.id) -> {
                        IconButton(
                            onClick = { TransferManager.retry(primary.id) },
                            modifier = Modifier.size(30.dp)
                        ) {
                            Icon(
                                imageVector = Icons.Rounded.Replay,
                                contentDescription = "重试",
                                tint = D1Cobalt,
                                modifier = Modifier.size(17.dp)
                            )
                        }
                        IconButton(
                            onClick = onDismissOrClear,
                            modifier = Modifier.size(30.dp)
                        ) {
                            Icon(
                                imageVector = Icons.Rounded.Close,
                                contentDescription = "清除",
                                tint = D1InkMuted,
                                modifier = Modifier.size(17.dp)
                            )
                        }
                    }
                    else -> {
                        TextButton(
                            onClick = onDismissOrClear,
                            contentPadding = PaddingValues(horizontal = 6.dp, vertical = 0.dp)
                        ) {
                            Text("清除", fontSize = 11.sp, color = D1InkSecondary)
                        }
                    }
                }
            }
            if ((primary.status == TransferStatus.RUNNING || primary.status == TransferStatus.PAUSED) &&
                primary.progressPct != null
            ) {
                LinearProgressIndicator(
                    progress = { (primary.progressPct / 100f).coerceIn(0f, 1f) },
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(3.dp),
                    color = accent,
                    trackColor = softBg
                )
            } else if (primary.status == TransferStatus.RUNNING) {
                LinearProgressIndicator(
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(3.dp),
                    color = accent,
                    trackColor = softBg
                )
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun TransferQueueSheet(
    transfers: List<TransferRecord>,
    onDismiss: () -> Unit
) {
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = D1Card
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp)
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically
            ) {
                Text(
                    text = "全部传输任务 (${transfers.size})",
                    fontSize = 16.sp,
                    fontWeight = FontWeight.Bold,
                    color = D1InkPrimary,
                    style = TnumStyle,
                    modifier = Modifier.weight(1f)
                )
                if (transfers.any {
                        it.status == TransferStatus.COMPLETED ||
                            it.status == TransferStatus.FAILED ||
                            it.status == TransferStatus.CANCELED
                    }
                ) {
                    TextButton(onClick = { TransferManager.clearCompleted() }) {
                        Text("清除已完成", fontSize = 12.sp, color = D1Cobalt, fontWeight = FontWeight.SemiBold)
                    }
                }
            }

            if (transfers.isEmpty()) {
                Text(
                    text = "当前没有传输任务",
                    fontSize = 13.sp,
                    color = D1InkMuted,
                    modifier = Modifier.padding(vertical = 24.dp)
                )
            } else {
                LazyColumn(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(max = 420.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    items(transfers, key = { it.id }) { rec ->
                        TransferRecordCard(rec = rec)
                    }
                }
            }
        }
    }
}

@Composable
private fun TransferRecordCard(rec: TransferRecord) {
    val context = LocalContext.current
    var nowTickMs by remember(rec.id, rec.status) { mutableStateOf(System.currentTimeMillis()) }
    LaunchedEffect(rec.id, rec.status) {
        if (rec.status == TransferStatus.RUNNING) {
            while (true) {
                nowTickMs = System.currentTimeMillis()
                delay(1_000L)
            }
        }
    }
    val accent = when (rec.status) {
        TransferStatus.COMPLETED -> D1Green
        TransferStatus.FAILED -> D1Danger
        TransferStatus.PAUSED -> D1Amber
        TransferStatus.CANCELED -> D1InkMuted
        else -> D1Cobalt
    }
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
                        Surface(shape = RoundedCornerShape(5.dp), color = D1SlateSoft) {
                            Text(
                                text = rec.hostName,
                                fontSize = 10.sp,
                                color = D1InkSecondary,
                                modifier = Modifier.padding(horizontal = 5.dp, vertical = 1.dp)
                            )
                        }
                        Text(
                            text = if (rec.status == TransferStatus.RUNNING) {
                                val elapsedMs = (nowTickMs - rec.startedAtMs).coerceAtLeast(0L)
                                val etaMs = TransferManager.computeEtaMs(rec.bytesDone, rec.totalBytes, rec.speedBytesPerSec)
                                buildString {
                                    if (rec.detail.isNotBlank()) append("${rec.detail} · ")
                                    append("已用 ${TransferManager.formatDurationShort(elapsedMs)}")
                                    if (etaMs != null) {
                                        append(" · 剩余 ~${TransferManager.formatDurationShort(etaMs)}")
                                    }
                                }
                            } else {
                                rec.detail
                            },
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
                        text = if (rec.status == TransferStatus.RUNNING && rec.progressPct != null) {
                            "${rec.progressPct}%"
                        } else {
                            rec.status
                        },
                        fontSize = 11.sp,
                        fontWeight = FontWeight.SemiBold,
                        style = TnumStyle,
                        color = accent
                    )
                    if (rec.speedText.isNotBlank() && rec.status == TransferStatus.RUNNING) {
                        Text(
                            text = rec.speedText,
                            fontSize = 10.sp,
                            color = D1InkMuted,
                            style = TnumStyle
                        )
                    }
                }
            }
            if ((rec.status == TransferStatus.RUNNING || rec.status == TransferStatus.PAUSED) &&
                rec.progressPct != null
            ) {
                LinearProgressIndicator(
                    progress = { (rec.progressPct / 100f).coerceIn(0f, 1f) },
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(4.dp)
                        .clip(RoundedCornerShape(999.dp)),
                    color = accent,
                    trackColor = D1CobaltSoft
                )
            }
            val hasCompletedDownloadUri = rec.status == TransferStatus.COMPLETED &&
                rec.direction == "down" &&
                !rec.savedUriString.isNullOrBlank()
            if (hasCompletedDownloadUri || rec.canPause || rec.canResume || rec.canCancel || (rec.canRetry && TransferManager.hasRunner(rec.id))) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.End,
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    if (hasCompletedDownloadUri) {
                        val uriStr = rec.savedUriString.orEmpty()
                        val mime = rec.savedMimeType?.takeIf { it.isNotBlank() }
                            ?: inferMimeTypeFromFileName(rec.fileName)
                        TextButton(
                            onClick = { openSavedDownload(context, uriStr, mime) },
                            contentPadding = PaddingValues(horizontal = 8.dp, vertical = 0.dp)
                        ) {
                            Icon(
                                imageVector = Icons.Rounded.OpenInNew,
                                contentDescription = null,
                                tint = D1Cobalt,
                                modifier = Modifier.size(14.dp)
                            )
                            Spacer(Modifier.width(3.dp))
                            Text("打开", fontSize = 11.sp, color = D1Cobalt, fontWeight = FontWeight.SemiBold)
                        }
                        TextButton(
                            onClick = { shareSavedDownload(context, uriStr, mime, rec.fileName) },
                            contentPadding = PaddingValues(horizontal = 8.dp, vertical = 0.dp)
                        ) {
                            Icon(
                                imageVector = Icons.Rounded.Share,
                                contentDescription = null,
                                tint = D1InkPrimary,
                                modifier = Modifier.size(14.dp)
                            )
                            Spacer(Modifier.width(3.dp))
                            Text("分享", fontSize = 11.sp, color = D1InkPrimary, fontWeight = FontWeight.SemiBold)
                        }
                    }
                    if (rec.canPause) {
                        TextButton(
                            onClick = { TransferManager.pause(rec.id) },
                            contentPadding = PaddingValues(horizontal = 8.dp, vertical = 0.dp)
                        ) {
                            Text("暂停", fontSize = 11.sp, color = D1Cobalt, fontWeight = FontWeight.SemiBold)
                        }
                    }
                    if (rec.canResume) {
                        TextButton(
                            onClick = { TransferManager.resume(rec.id) },
                            contentPadding = PaddingValues(horizontal = 8.dp, vertical = 0.dp)
                        ) {
                            Text("继续", fontSize = 11.sp, color = D1Cobalt, fontWeight = FontWeight.SemiBold)
                        }
                    }
                    if (rec.canRetry && TransferManager.hasRunner(rec.id)) {
                        TextButton(
                            onClick = { TransferManager.retry(rec.id) },
                            contentPadding = PaddingValues(horizontal = 8.dp, vertical = 0.dp)
                        ) {
                            Text("重试", fontSize = 11.sp, color = D1Cobalt, fontWeight = FontWeight.SemiBold)
                        }
                    }
                    if (rec.canCancel) {
                        TextButton(
                            onClick = { TransferManager.cancel(rec.id) },
                            contentPadding = PaddingValues(horizontal = 8.dp, vertical = 0.dp)
                        ) {
                            Text("取消传输", fontSize = 11.sp, color = D1Danger)
                        }
                    }
                }
            }
        }
    }
}

private fun normalizeCustomShortcutKey(path: String): String = normalizeShortcutPathKey(path)

@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
@Composable
private fun TransferTab(
    hosts: List<DeviceItem>,
    selectedHostId: String,
    onSelectHost: (String) -> Unit,
    status: P2pStatus,
    controllerUrl: String,
    masterToken: String,
    networkConfig: NetworkConfig,
    bindStore: BindStore,
    isResumed: Boolean,
    isThirdPartyVpnActive: Boolean,
    isReconnecting: Boolean,
    forceProxyChannelTick: Int,
    onRetryDirect: (String) -> Unit,
    onEnableFileProxy: (onDone: () -> Unit) -> Unit,
    onNotify: (String, Boolean) -> Unit
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val transfers by TransferManager.transfers.collectAsState()
    val selectableHosts = remember(hosts) {
        val online = hosts.filter { it.online }
        if (online.isNotEmpty()) online else hosts
    }
    val activeHost = selectableHosts.firstOrNull { it.deviceId == selectedHostId } ?: selectableHosts.firstOrNull()
    val activeHostKey = activeHost?.deviceId.orEmpty()
    val isWindowsHost = activeHost?.isWindows ?: true
    val hostDisplayName = activeHost?.name?.ifBlank { activeHost.deviceId } ?: "默认主机"

    var channelMode by remember { mutableStateOf("auto") } // "auto" | "direct" | "proxy"
    LaunchedEffect(forceProxyChannelTick) {
        if (forceProxyChannelTick > 0) {
            channelMode = "proxy"
        }
    }
    var isGridMode by remember { mutableStateOf(bindStore.fileBrowserGridMode) }
    var pendingUploadConflict by remember { mutableStateOf<List<Pair<Uri, String>>?>(null) }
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

    // Key browser state strictly on activeHost?.deviceId (NOT activeChannel) so backgrounding or
    // transient tunnel hiccups never wipe the user's open folder or scroll position.
    val initialCache = remember(activeHostKey) { FileBrowserStateCache.get(activeHostKey) }
    var browsingPath by remember(activeHostKey) { mutableStateOf(initialCache.browsingPath) }
    var entries by remember(activeHostKey) { mutableStateOf(initialCache.entries) }
    var navBackStack by remember(activeHostKey) { mutableStateOf(initialCache.navBackStack) }
    var diskRoots by remember(activeHostKey) { mutableStateOf<List<String>>(emptyList()) }
    var shortcuts by remember(activeHostKey) { mutableStateOf<List<ShortcutEntry>>(emptyList()) }
    var customShortcuts by remember(activeHostKey) { mutableStateOf(bindStore.loadCustomShortcuts(activeHostKey)) }
    var shortcutPrefs by remember(activeHostKey) { mutableStateOf(bindStore.loadShortcutPrefs(activeHostKey)) }
    var defaultHomeDir by remember(activeHostKey) { mutableStateOf(bindStore.loadDefaultHomeDir(activeHostKey)) }
    var isEditingShortcuts by remember(activeHostKey) { mutableStateOf(false) }
    var renamingShortcutTarget by remember(activeHostKey) { mutableStateOf<Pair<ShortcutEntry, Boolean>?>(null) }
    var showAddCustomShortcutDialog by remember(activeHostKey) { mutableStateOf(false) }
    var sortField by remember(activeHostKey) { mutableStateOf(FileSortField.NAME) }
    var sortAscending by remember(activeHostKey) { mutableStateOf(true) }
    var typeFilter by remember(activeHostKey, browsingPath) { mutableStateOf(FileTypeFilter.ALL) }
    var searchQuery by remember(activeHostKey, browsingPath) { mutableStateOf("") }
    var showSortMenu by remember { mutableStateOf(false) }
    var isLoadingRoots by remember(activeHostKey) { mutableStateOf(false) }
    var isLoadingDir by remember(activeHostKey) { mutableStateOf(false) }
    var isSilentRefreshing by remember(activeHostKey) { mutableStateOf(false) }
    var isReconnectingHint by remember(activeHostKey) { mutableStateOf(false) }
    var isMutatingFs by remember(activeHostKey) { mutableStateOf(false) }
    var rootsError by remember(activeHostKey) { mutableStateOf<String?>(null) }
    var browserError by remember(activeHostKey) { mutableStateOf<String?>(null) }
    var browserMessage by remember(activeHostKey) { mutableStateOf("") }
    var showPullDialog by remember { mutableStateOf(false) }
    var showMkdirDialog by remember { mutableStateOf(false) }
    var pendingRenameEntry by remember { mutableStateOf<FileEntry?>(null) }
    var pendingDeleteEntry by remember { mutableStateOf<FileEntry?>(null) }
    var selectedPaths by remember(activeHostKey, browsingPath) { mutableStateOf(setOf<String>()) }
    var showBatchDeleteConfirm by remember { mutableStateOf(false) }
    var batchProgressText by remember(activeHostKey, browsingPath) { mutableStateOf<String?>(null) }
    var previewEntry by remember(activeHostKey) { mutableStateOf<FileEntry?>(null) }
    val browserListState = remember(activeHostKey) {
        LazyListState(
            firstVisibleItemIndex = initialCache.scrollIndex,
            firstVisibleItemScrollOffset = initialCache.scrollOffset
        )
    }

    val latestBrowsingPath by rememberUpdatedState(browsingPath)
    val latestEntries by rememberUpdatedState(entries)
    val latestNavBackStack by rememberUpdatedState(navBackStack)

    LaunchedEffect(activeHostKey, browsingPath, entries, navBackStack) {
        FileBrowserStateCache.updateFolder(activeHostKey, browsingPath, entries, navBackStack)
    }

    DisposableEffect(activeHostKey) {
        onDispose {
            FileBrowserStateCache.updateFolder(
                activeHostKey,
                latestBrowsingPath,
                latestEntries,
                latestNavBackStack
            )
        }
    }

    LaunchedEffect(activeHostKey, browsingPath, browserListState) {
        snapshotFlow {
            browserListState.firstVisibleItemIndex to browserListState.firstVisibleItemScrollOffset
        }
            .distinctUntilChanged()
            .collect { (idx, off) ->
                FileBrowserStateCache.updateScroll(activeHostKey, browsingPath, idx, off)
            }
    }

    val visibleShortcuts = remember(shortcuts, shortcutPrefs) {
        resolveVisibleShortcuts(shortcuts, shortcutPrefs)
    }
    val hiddenShortcuts = remember(shortcuts, shortcutPrefs) {
        resolveHiddenShortcuts(shortcuts, shortcutPrefs)
    }

    val defaultUploadBasePath = remember(browsingPath, visibleShortcuts, customShortcuts, diskRoots, isWindowsHost) {
        browsingPath
            ?: customShortcuts.firstOrNull()?.path
            ?: visibleShortcuts.firstOrNull { it.kind.equals("downloads", ignoreCase = true) }?.path
            ?: visibleShortcuts.firstOrNull()?.path
            ?: diskRoots.firstOrNull()
            ?: if (isWindowsHost) "C:\\" else "/"
    }

    val reloadCurrentFolderSilent: (String) -> Unit = { path ->
        val hostId = activeHost?.deviceId.orEmpty()
        if (hostId.isNotBlank()) {
            when (activeChannel) {
                "proxy" -> {
                    scope.launch {
                        isSilentRefreshing = true
                        val res = ControllerClient.proxyFsList(controllerUrl, masterToken, hostId, path)
                        if (browsingPath != null && normalizePathForComparison(browsingPath) == normalizePathForComparison(path)) {
                            res.onSuccess { list ->
                                val sorted = list
                                    .distinctBy { it.path }
                                    .sortedWith(compareByDescending<FileEntry> { it.isDir }.thenBy { it.name.lowercase(Locale.US) })
                                entries = sorted
                                val validPaths = sorted.map { it.path }.toSet()
                                selectedPaths = selectedPaths.filter { it in validPaths }.toSet()
                                browserError = null
                                isReconnectingHint = false
                                browserMessage = "共 ${sorted.size} 项（应急代理）"
                            }.onFailure {
                                if (entries.isNotEmpty()) {
                                    isReconnectingHint = true
                                }
                            }
                        }
                        isSilentRefreshing = false
                    }
                }
                "direct" -> {
                    if (P2pForegroundService.isEngineActive() && isDirectConnected) {
                        scope.launch {
                            isSilentRefreshing = true
                            val raw = withContext(Dispatchers.IO) {
                                P2pForegroundService.withActiveHandle { h ->
                                    P2pNative.nativeFsListPeer(h, hostId, path)
                                }
                            }
                            if (browsingPath != null && normalizePathForComparison(browsingPath) == normalizePathForComparison(path)) {
                                if (raw != null && parseNativeError(raw) == null) {
                                    runCatching {
                                        val sorted = P2pJsonParser.parseFileList(raw)
                                            .distinctBy { it.path }
                                            .sortedWith(compareByDescending<FileEntry> { it.isDir }.thenBy { it.name.lowercase(Locale.US) })
                                        entries = sorted
                                        val validPaths = sorted.map { it.path }.toSet()
                                        selectedPaths = selectedPaths.filter { it in validPaths }.toSet()
                                        browserError = null
                                        isReconnectingHint = false
                                        browserMessage = "共 ${sorted.size} 项（直连）"
                                    }
                                } else if (entries.isNotEmpty()) {
                                    isReconnectingHint = true
                                }
                            }
                            isSilentRefreshing = false
                        }
                    } else if (entries.isNotEmpty()) {
                        isReconnectingHint = true
                    }
                }
                else -> {
                    if (entries.isNotEmpty()) {
                        isReconnectingHint = true
                    }
                }
            }
        }
    }

    fun openFolder(path: String, pushHistory: Boolean = true) {
        val hostId = activeHost?.deviceId.orEmpty()
        if (hostId.isBlank()) {
            onNotify("请先选择目标主机", true)
        } else if (path == browsingPath && entries.isNotEmpty() && browserError == null) {
            reloadCurrentFolderSilent(path)
        } else if (activeChannel == "proxy") {
            val prevPath = browsingPath
            val changingDir = prevPath == null || normalizeShortcutPathKey(prevPath) != normalizeShortcutPathKey(path)
            if (changingDir && pushHistory) {
                navBackStack = pushNavigationOrigin(navBackStack, prevPath, path)
            }
            browsingPath = path
            if (changingDir) {
                entries = emptyList()
                isReconnectingHint = false
            }
            scope.launch {
                isLoadingDir = true
                browserError = null
                browserMessage = "通过应急代理读取目录中..."
                val res = ControllerClient.proxyFsList(controllerUrl, masterToken, hostId, path)
                if (browsingPath == path) {
                    res.onSuccess { list ->
                        val sorted = list
                            .distinctBy { it.path }
                            .sortedWith(compareByDescending<FileEntry> { it.isDir }.thenBy { it.name.lowercase(Locale.US) })
                        entries = sorted
                        isReconnectingHint = false
                        browserMessage = "共 ${sorted.size} 项（应急代理）"
                    }.onFailure { err ->
                        if (entries.isEmpty()) {
                            browserError = err.message ?: "读取失败"
                            browserMessage = "读取失败: ${err.message}"
                            onNotify("应急代理读取失败: ${err.message}", true)
                        } else {
                            isReconnectingHint = true
                        }
                    }
                    isLoadingDir = false
                }
            }
        } else if (activeChannel == "direct") {
            if (!P2pForegroundService.isEngineActive() || !isDirectConnected) {
                if (entries.isEmpty()) {
                    browserError = "尚未与该主机建立直连隧道"
                    onNotify("尚未连接直连隧道", true)
                } else {
                    isReconnectingHint = true
                }
            } else {
                val prevPath = browsingPath
                val changingDir = prevPath == null || normalizeShortcutPathKey(prevPath) != normalizeShortcutPathKey(path)
                if (changingDir && pushHistory) {
                    navBackStack = pushNavigationOrigin(navBackStack, prevPath, path)
                }
                browsingPath = path
                if (changingDir) {
                    entries = emptyList()
                    isReconnectingHint = false
                }
                scope.launch {
                    isLoadingDir = true
                    browserError = null
                    browserMessage = "读取目录中..."
                    val raw = withContext(Dispatchers.IO) {
                        P2pForegroundService.withActiveHandle { h ->
                            P2pNative.nativeFsListPeer(h, hostId, path)
                        }
                    }
                    if (browsingPath == path) {
                        if (raw == null) {
                            if (entries.isEmpty()) {
                                browserError = "直连隧道已断开"
                                browserMessage = "直连隧道已断开"
                                onNotify("直连隧道已断开", true)
                            } else {
                                isReconnectingHint = true
                            }
                        } else {
                            val nativeErr = parseNativeError(raw)
                            if (nativeErr != null) {
                                if (entries.isEmpty()) {
                                    browserError = nativeErr
                                    browserMessage = "读取失败: $nativeErr"
                                } else {
                                    isReconnectingHint = true
                                }
                            } else {
                                runCatching {
                                    val sorted = P2pJsonParser.parseFileList(raw)
                                        .distinctBy { it.path }
                                        .sortedWith(compareByDescending<FileEntry> { it.isDir }.thenBy { it.name.lowercase(Locale.US) })
                                    entries = sorted
                                    isReconnectingHint = false
                                    browserMessage = "共 ${sorted.size} 项（直连）"
                                }.onFailure { err ->
                                    if (entries.isEmpty()) {
                                        browserError = err.message ?: "解析目录失败"
                                        browserMessage = "读取失败: ${err.message}"
                                    } else {
                                        isReconnectingHint = true
                                    }
                                }
                            }
                        }
                        isLoadingDir = false
                    }
                }
            }
        } else {
            onNotify("尚未建立直连隧道，请先开启应急文件代理", true)
        }
    }

    val loadRootsAndShortcuts: () -> Unit = {
        val hostId = activeHost?.deviceId.orEmpty()
        if (hostId.isNotBlank()) {
            when (activeChannel) {
                "proxy" -> {
                    scope.launch {
                        isLoadingRoots = true
                        rootsError = null
                        val rootsRes = ControllerClient.proxyFsRoots(controllerUrl, masterToken, hostId)
                        val scRes = ControllerClient.proxyFsShortcuts(controllerUrl, masterToken, hostId)
                        val combinedRoots = (rootsRes.getOrNull().orEmpty() + scRes.getOrNull()?.roots.orEmpty())
                            .map { it.trim() }
                            .filter { it.isNotEmpty() }
                            .distinct()
                        diskRoots = combinedRoots
                        shortcuts = scRes.getOrNull()?.shortcuts.orEmpty()
                        if (combinedRoots.isEmpty() && scRes.isFailure && rootsRes.isFailure) {
                            rootsError = scRes.exceptionOrNull()?.message
                                ?: rootsRes.exceptionOrNull()?.message
                                ?: "加载远端磁盘失败"
                        }
                        isLoadingRoots = false
                    }
                }
                "direct" -> {
                    if (isDirectConnected && P2pForegroundService.isEngineActive()) {
                        scope.launch {
                            isLoadingRoots = true
                            rootsError = null
                            val (roots, discoveredShortcuts, errMsg) = withContext(Dispatchers.IO) {
                                val raw = P2pForegroundService.withActiveHandle { h ->
                                    P2pNative.nativeFsListPeer(h, hostId, "")
                                }
                                if (raw == null) {
                                    Triple(emptyList<String>(), emptyList<ShortcutEntry>(), "直连隧道未就绪")
                                } else {
                                    val nativeErr = parseNativeError(raw)
                                    if (nativeErr != null) {
                                        Triple(emptyList<String>(), emptyList<ShortcutEntry>(), nativeErr)
                                    } else {
                                        val parsedRoots = runCatching {
                                            P2pJsonParser.parseFileList(raw)
                                                .mapNotNull { it.path.ifBlank { it.name }.trim().takeIf(String::isNotEmpty) }
                                                .distinct()
                                        }.getOrElse {
                                            return@withContext Triple(
                                                emptyList<String>(),
                                                emptyList<ShortcutEntry>(),
                                                it.message ?: "解析磁盘根目录失败"
                                            )
                                        }
                                        val foundShortcuts = P2pForegroundService.withActiveHandle { h ->
                                            discoverDirectShortcuts(h, hostId, parsedRoots)
                                        }.orEmpty()
                                        Triple(parsedRoots, foundShortcuts, null)
                                    }
                                }
                            }
                            diskRoots = roots
                            shortcuts = discoveredShortcuts
                            rootsError = errMsg
                            isLoadingRoots = false
                        }
                    } else {
                        diskRoots = emptyList()
                        shortcuts = emptyList()
                        rootsError = null
                        isLoadingRoots = false
                    }
                }
                else -> {
                    diskRoots = emptyList()
                    shortcuts = emptyList()
                    rootsError = null
                    isLoadingRoots = false
                }
            }
        }
    }

    LaunchedEffect(activeHost?.deviceId, activeChannel, isDirectConnected, networkConfig.allowFileProxy) {
        loadRootsAndShortcuts()
        val currentPath = browsingPath
        if (currentPath != null && (activeChannel == "proxy" || (activeChannel == "direct" && isDirectConnected))) {
            reloadCurrentFolderSilent(currentPath)
        } else if (currentPath != null && entries.isNotEmpty() && activeChannel != "proxy" && !(activeChannel == "direct" && isDirectConnected)) {
            isReconnectingHint = true
        }
    }

    LaunchedEffect(isResumed, activeHost?.deviceId) {
        if (isResumed) {
            val hostId = activeHost?.deviceId.orEmpty()
            customShortcuts = bindStore.loadCustomShortcuts(hostId)
            shortcutPrefs = bindStore.loadShortcutPrefs(hostId)
            defaultHomeDir = bindStore.loadDefaultHomeDir(hostId)
            val currentPath = browsingPath
            if (currentPath != null) {
                reloadCurrentFolderSilent(currentPath)
            }
        }
    }

    BackHandler(enabled = browsingPath != null) {
        val current = browsingPath ?: return@BackHandler
        if (selectedPaths.isNotEmpty()) {
            selectedPaths = emptySet()
            return@BackHandler
        }
        val popped = popNavigationOrigin(navBackStack)
        if (popped != null) {
            val (prev, remaining) = popped
            navBackStack = remaining
            if (prev == null) {
                browsingPath = null
                entries = emptyList()
                browserError = null
                isReconnectingHint = false
            } else {
                openFolder(prev, pushHistory = false)
            }
            return@BackHandler
        }
        if (isTopLevelRoot(current, diskRoots, isWindowsHost)) {
            browsingPath = null
            navBackStack = emptyList()
            entries = emptyList()
            browserError = null
            isReconnectingHint = false
        } else {
            openFolder(parentPath(current, isPathWindows(current, isWindowsHost)), pushHistory = false)
        }
    }

    val enqueueUploadUri: (Uri, String?) -> Unit = { uri, nameOverride ->
        val hostId = activeHost?.deviceId.orEmpty()
        val appContext = context.applicationContext
        val rawFileName = nameOverride?.takeIf { it.isNotBlank() }
            ?: queryDisplayName(appContext, uri)
            ?: "upload_${System.currentTimeMillis()}"
        val cleanedName = rawFileName.replace('/', '_').replace('\\', '_').trim()
        val fileName = if (cleanedName.isBlank() || cleanedName == "." || cleanedName == "..") "upload_${System.currentTimeMillis()}" else cleanedName
        val targetFolder = browsingPath ?: defaultUploadBasePath
        val pathUsesWindows = isPathWindows(targetFolder, isWindowsHost)
        val remoteSep = if (pathUsesWindows) "\\" else "/"
        val remotePath = targetFolder.trimEnd('/', '\\') + remoteSep + fileName

        if (activeChannel == "proxy") {
            if (hostId.isBlank()) {
                onNotify("请先选择目标主机", true)
            } else {
                val recId = "up-${UUID.randomUUID()}"
                val totalSize = queryFileSize(appContext, uri) ?: -1L
                val capturedController = controllerUrl
                val capturedToken = masterToken
                TransferManager.add(
                    TransferRecord(
                        id = recId,
                        hostId = hostId,
                        hostName = hostDisplayName,
                        fileName = fileName,
                        direction = "up",
                        status = TransferStatus.RUNNING,
                        detail = "应急代理 · $targetFolder",
                        progressPct = 0,
                        totalBytes = totalSize.coerceAtLeast(0L)
                    )
                )
                TransferManager.launch(recId) {
                    var lastError: Throwable? = null
                    var succeededSha: String? = null
                    val maxAttempts = 4 // initial try + 3 auto-retries
                    for (attempt in 1..maxAttempts) {
                        if (TransferManager.isStopped(recId)) return@launch
                        if (attempt > 1) {
                            TransferManager.update(
                                id = recId,
                                statusText = TransferStatus.RUNNING,
                                detail = "网络波动，正在自动重试 (${attempt - 1}/3)…",
                                progressPct = 0,
                                speedText = "",
                                bytesDone = 0L,
                                totalBytes = totalSize.coerceAtLeast(0L),
                                speedBytesPerSec = 0L
                            )
                            delay(1_500L)
                            if (TransferManager.isStopped(recId)) return@launch
                        }
                        val attemptRes = withContext(Dispatchers.IO) {
                            runCatching {
                                appContext.contentResolver.openInputStream(uri)?.use { input ->
                                    ControllerClient.proxyFsUploadFile(
                                        controllerUrl = capturedController,
                                        token = capturedToken,
                                        deviceId = hostId,
                                        remotePath = remotePath,
                                        inputStream = input,
                                        totalBytes = totalSize,
                                        shouldContinue = { !TransferManager.isStopped(recId) },
                                        onProgress = { done, total, _ ->
                                            TransferManager.reportProgress(recId, done, total)
                                        }
                                    ).getOrThrow()
                                } ?: error("无法读取所选文件")
                            }
                        }
                        val err = attemptRes.exceptionOrNull()
                        if (attemptRes.isSuccess) {
                            succeededSha = attemptRes.getOrNull().orEmpty()
                            lastError = null
                            break
                        } else if (err is TransferInterruptedException || TransferManager.isStopped(recId)) {
                            return@launch
                        } else {
                            lastError = err
                            val isTransient = err is IOException
                            if (!isTransient || attempt >= maxAttempts) break
                        }
                    }
                    if (succeededSha != null) {
                        val sha = succeededSha.orEmpty()
                        val note = if (sha.isNotBlank()) "SHA256 ${sha.take(10)}…" else "应急代理完成"
                        val accepted = TransferManager.update(recId, TransferStatus.COMPLETED, note, 100, "")
                        if (accepted) {
                            withContext(Dispatchers.Main) {
                                onNotify("已通过应急代理上传 $fileName", false)
                                if (browsingPath != null && normalizePathForComparison(browsingPath) == normalizePathForComparison(targetFolder)) {
                                    reloadCurrentFolderSilent(targetFolder)
                                }
                            }
                        }
                    } else if (!TransferManager.isStopped(recId)) {
                        val msg = UserFacingMessages.transferErrorToChinese(lastError?.message, null)
                        val accepted = TransferManager.update(recId, TransferStatus.FAILED, msg, null, "")
                        if (accepted) {
                            withContext(Dispatchers.Main) { onNotify("应急代理上传失败：$msg", true) }
                        }
                    }
                }
            }
        } else if (activeChannel == "direct") {
            if (hostId.isBlank() || !P2pForegroundService.isEngineActive()) {
                onNotify("尚未连接直连隧道，无法上传", true)
            } else {
                val recId = "up-${UUID.randomUUID()}"
                val totalSize = queryFileSize(appContext, uri) ?: -1L
                val capturedLocalApi = status.localApiUrl?.trim().orEmpty()
                val capturedToken = masterToken
                TransferManager.add(
                    TransferRecord(
                        id = recId,
                        hostId = hostId,
                        hostName = hostDisplayName,
                        fileName = fileName,
                        direction = "up",
                        status = TransferStatus.RUNNING,
                        detail = "直连 · $targetFolder",
                        progressPct = if (capturedLocalApi.isNotBlank()) 0 else null,
                        totalBytes = totalSize.coerceAtLeast(0L)
                    )
                )
                TransferManager.launch(recId) {
                    if (capturedLocalApi.isNotBlank()) {
                        var lastError: Throwable? = null
                        var succeededSha: String? = null
                        val maxAttempts = 4
                        for (attempt in 1..maxAttempts) {
                            if (TransferManager.isStopped(recId)) return@launch
                            if (attempt > 1) {
                                TransferManager.update(
                                    id = recId,
                                    statusText = TransferStatus.RUNNING,
                                    detail = "直连波动，正在自动重试 (${attempt - 1}/3)…",
                                    progressPct = 0,
                                    speedText = "",
                                    bytesDone = 0L,
                                    totalBytes = totalSize.coerceAtLeast(0L),
                                    speedBytesPerSec = 0L
                                )
                                delay(1_500L)
                                if (TransferManager.isStopped(recId)) return@launch
                            }
                            val attemptRes = withContext(Dispatchers.IO) {
                                runCatching {
                                    appContext.contentResolver.openInputStream(uri)?.use { input ->
                                        ControllerClient.localApiUploadFile(
                                            localApiUrl = capturedLocalApi,
                                            peerDeviceId = hostId,
                                            remotePath = remotePath,
                                            inputStream = input,
                                            totalBytes = totalSize,
                                            token = capturedToken,
                                            shouldContinue = { !TransferManager.isStopped(recId) },
                                            onProgress = { done, total, _ ->
                                                TransferManager.reportProgress(recId, done, total)
                                            }
                                        ).getOrThrow()
                                    } ?: error("无法读取所选文件")
                                }
                            }
                            val err = attemptRes.exceptionOrNull()
                            if (attemptRes.isSuccess) {
                                succeededSha = attemptRes.getOrNull().orEmpty()
                                lastError = null
                                break
                            } else if (err is TransferInterruptedException || TransferManager.isStopped(recId)) {
                                return@launch
                            } else {
                                lastError = err
                                if (err !is IOException || attempt >= maxAttempts) break
                            }
                        }
                        if (succeededSha != null) {
                            val sha = succeededSha.orEmpty()
                            val note = if (sha.isNotBlank()) "SHA256 ${sha.take(10)}…" else ""
                            val accepted = TransferManager.update(recId, TransferStatus.COMPLETED, note, 100, "")
                            if (accepted) {
                                withContext(Dispatchers.Main) {
                                    onNotify("已上传 $fileName 至 $hostDisplayName", false)
                                    if (browsingPath != null && normalizePathForComparison(browsingPath) == normalizePathForComparison(targetFolder)) {
                                        reloadCurrentFolderSilent(targetFolder)
                                    }
                                }
                            }
                        } else if (!TransferManager.isStopped(recId)) {
                            val msg = UserFacingMessages.transferErrorToChinese(lastError?.message, null)
                            val accepted = TransferManager.update(recId, TransferStatus.FAILED, msg, null, "")
                            if (accepted) {
                                withContext(Dispatchers.Main) { onNotify("上传失败：$msg", true) }
                            }
                        }
                        return@launch
                    }

                    // Fallback to JNI when localApiUrl is unavailable
                    val cacheFile = File(appContext.cacheDir, "p2p_up_${recId}_${fileName.replace(Regex("[^A-Za-z0-9._-]"), "_")}")
                    try {
                        withContext(Dispatchers.IO) {
                            appContext.contentResolver.openInputStream(uri)?.use { input ->
                                cacheFile.outputStream().use { output -> input.copyTo(output) }
                            } ?: error("无法读取所选文件")
                        }
                        var trResult: TransferResult? = null
                        var lastErr: Throwable? = null
                        val maxAttempts = 4
                        for (attempt in 1..maxAttempts) {
                            if (TransferManager.isStopped(recId)) return@launch
                            if (attempt > 1) {
                                TransferManager.update(
                                    recId,
                                    TransferStatus.RUNNING,
                                    "隧道波动，正在自动重试 (${attempt - 1}/3)…",
                                    null,
                                    ""
                                )
                                delay(1_500L)
                                if (TransferManager.isStopped(recId)) return@launch
                            }
                            val res = withContext(Dispatchers.IO) {
                                runCatching {
                                    val raw = P2pForegroundService.withActiveHandle { h ->
                                        P2pNative.nativeFsUploadPeer(h, hostId, cacheFile.absolutePath, remotePath)
                                    } ?: error("直连隧道已断开")
                                    P2pJsonParser.parseTransfer(raw)
                                }
                            }
                            if (res.isSuccess) {
                                val tr = res.getOrThrow()
                                if (tr.ok) {
                                    trResult = tr
                                    lastErr = null
                                    break
                                } else {
                                    lastErr = IOException(tr.error ?: "code=${tr.errorCode}")
                                    if (attempt >= maxAttempts) {
                                        trResult = tr
                                        break
                                    }
                                }
                            } else {
                                lastErr = res.exceptionOrNull()
                                if (attempt >= maxAttempts) break
                            }
                        }
                        if (TransferManager.isStopped(recId)) return@launch
                        if (trResult != null && trResult!!.ok) {
                            val accepted = TransferManager.update(
                                recId,
                                TransferStatus.COMPLETED,
                                "SHA256 ${trResult!!.sha256.take(10)}…",
                                100,
                                ""
                            )
                            if (accepted) {
                                withContext(Dispatchers.Main) {
                                    onNotify("已上传 $fileName 至 $hostDisplayName", false)
                                    if (browsingPath != null && normalizePathForComparison(browsingPath) == normalizePathForComparison(targetFolder)) {
                                        reloadCurrentFolderSilent(targetFolder)
                                    }
                                }
                            }
                        } else {
                            val errText = if (trResult != null) {
                                UserFacingMessages.transferErrorToChinese(trResult!!.error, trResult!!.errorCode)
                            } else {
                                UserFacingMessages.transferErrorToChinese(lastErr?.message, null)
                            }
                            val accepted = TransferManager.update(recId, TransferStatus.FAILED, errText, null, "")
                            if (accepted) {
                                withContext(Dispatchers.Main) { onNotify("上传失败：$errText", true) }
                            }
                        }
                    } finally {
                        if (!TransferManager.isPaused(recId)) {
                            runCatching { cacheFile.delete() }
                        }
                    }
                }
            }
        } else {
            onNotify("尚未建立直连隧道，请先开启应急文件代理", true)
        }
    }

    val pullRemoteFile: (String) -> Unit = { remotePath ->
        val hostId = activeHost?.deviceId.orEmpty()
        val appContext = context.applicationContext
        val fileName = remotePath.substringAfterLast('/').substringAfterLast('\\').ifBlank { "download.bin" }

        if (activeChannel == "proxy") {
            if (hostId.isBlank()) {
                onNotify("请先选择目标主机", true)
            } else {
                val recId = "dl-${UUID.randomUUID()}"
                val safeFileName = fileName.replace(Regex("[^A-Za-z0-9._-]"), "_")
                val partFile = File(appContext.cacheDir, "p2p_dl_${recId}_${safeFileName}.part")
                val capturedController = controllerUrl
                val capturedToken = masterToken
                TransferManager.add(
                    TransferRecord(
                        id = recId,
                        hostId = hostId,
                        hostName = hostDisplayName,
                        fileName = fileName,
                        direction = "down",
                        status = TransferStatus.RUNNING,
                        detail = "应急代理 · $remotePath",
                        progressPct = 0,
                        speedText = ""
                    )
                )
                TransferManager.launch(recId) {
                    val res = withContext(Dispatchers.IO) {
                        runCatching {
                            val bytes = ControllerClient.proxyFsDownloadToFile(
                                controllerUrl = capturedController,
                                token = capturedToken,
                                deviceId = hostId,
                                remotePath = remotePath,
                                destFile = partFile,
                                resumeFromPart = true,
                                shouldContinue = { !TransferManager.isStopped(recId) },
                                onProgress = { done, total, _ ->
                                    TransferManager.reportProgress(recId, done, total)
                                }
                            ).getOrThrow()
                            if (TransferManager.isStopped(recId)) throw TransferInterruptedException()
                            val saved = saveFileToDownloads(appContext, partFile, fileName)
                            runCatching { partFile.delete() }
                            bytes to saved
                        }
                    }
                    if (res.exceptionOrNull() is TransferInterruptedException || TransferManager.isStopped(recId)) {
                        if (TransferManager.isCanceled(recId)) {
                            runCatching { partFile.delete() }
                        }
                        return@launch
                    }
                    res.onSuccess { (bytes, saved) ->
                        val accepted = TransferManager.update(
                            id = recId,
                            statusText = TransferStatus.COMPLETED,
                            detail = "${formatBytes(bytes)} · ${saved.displayLabel}",
                            progressPct = 100,
                            speedText = "",
                            bytesDone = bytes,
                            totalBytes = bytes,
                            speedBytesPerSec = 0L,
                            savedUriString = saved.uri?.toString(),
                            savedMimeType = saved.mimeType
                        )
                        if (accepted) {
                            withContext(Dispatchers.Main) {
                                onNotify("已保存 $fileName 到 ${saved.displayLabel}", false)
                            }
                        }
                    }.onFailure { err ->
                        val msg = UserFacingMessages.transferErrorToChinese(err.message, null, isDownload = true)
                        val existingBytes = if (partFile.exists()) partFile.length() else 0L
                        val accepted = TransferManager.update(
                            id = recId,
                            statusText = TransferStatus.FAILED,
                            detail = msg,
                            progressPct = null,
                            speedText = "",
                            bytesDone = existingBytes,
                            totalBytes = null,
                            speedBytesPerSec = 0L,
                            errorMessage = msg
                        )
                        if (accepted) {
                            withContext(Dispatchers.Main) { onNotify("应急代理下载失败：$msg", true) }
                        }
                    }
                }
            }
        } else if (activeChannel == "direct") {
            if (hostId.isBlank() || !P2pForegroundService.isEngineActive()) {
                onNotify("尚未连接直连隧道，无法拉取", true)
            } else {
                val recId = "dl-${UUID.randomUUID()}"
                val safeFileName = fileName.replace(Regex("[^A-Za-z0-9._-]"), "_")
                val partFile = File(appContext.cacheDir, "p2p_direct_dl_${recId}_${safeFileName}.part")
                val capturedLocalApi = status.localApiUrl?.trim().orEmpty()
                val capturedToken = masterToken
                TransferManager.add(
                    TransferRecord(
                        id = recId,
                        hostId = hostId,
                        hostName = hostDisplayName,
                        fileName = fileName,
                        direction = "down",
                        status = TransferStatus.RUNNING,
                        detail = if (capturedLocalApi.isNotBlank()) "直连 · $remotePath" else remotePath,
                        progressPct = if (capturedLocalApi.isNotBlank()) 0 else null
                    )
                )
                TransferManager.launch(recId) {
                    if (capturedLocalApi.isNotBlank()) {
                        val res = withContext(Dispatchers.IO) {
                            runCatching {
                                val bytes = ControllerClient.localApiDownloadToFile(
                                    localApiUrl = capturedLocalApi,
                                    peerDeviceId = hostId,
                                    remotePath = remotePath,
                                    destFile = partFile,
                                    token = capturedToken,
                                    resumeFromPart = true,
                                    shouldContinue = { !TransferManager.isStopped(recId) },
                                    onProgress = { done, total, _ ->
                                        TransferManager.reportProgress(recId, done, total)
                                    }
                                ).getOrThrow()
                                if (TransferManager.isStopped(recId)) throw TransferInterruptedException()
                                val saved = saveFileToDownloads(appContext, partFile, fileName)
                                runCatching { partFile.delete() }
                                bytes to saved
                            }
                        }
                        if (res.exceptionOrNull() is TransferInterruptedException || TransferManager.isStopped(recId)) {
                            if (TransferManager.isCanceled(recId)) {
                                runCatching { partFile.delete() }
                            }
                            return@launch
                        }
                        res.onSuccess { (bytes, saved) ->
                            val accepted = TransferManager.update(
                                id = recId,
                                statusText = TransferStatus.COMPLETED,
                                detail = "${formatBytes(bytes)} · ${saved.displayLabel}",
                                progressPct = 100,
                                speedText = "",
                                bytesDone = bytes,
                                totalBytes = bytes,
                                speedBytesPerSec = 0L,
                                savedUriString = saved.uri?.toString(),
                                savedMimeType = saved.mimeType
                            )
                            if (accepted) {
                                withContext(Dispatchers.Main) {
                                    onNotify("已保存 $fileName 到 ${saved.displayLabel}", false)
                                }
                            }
                        }.onFailure { err ->
                            val msg = UserFacingMessages.transferErrorToChinese(err.message, null, isDownload = true)
                            val existingBytes = if (partFile.exists()) partFile.length() else 0L
                            val accepted = TransferManager.update(
                                id = recId,
                                statusText = TransferStatus.FAILED,
                                detail = msg,
                                progressPct = null,
                                speedText = "",
                                bytesDone = existingBytes,
                                totalBytes = null,
                                speedBytesPerSec = 0L,
                                errorMessage = msg
                            )
                            if (accepted) {
                                withContext(Dispatchers.Main) { onNotify("直连下载失败：$msg", true) }
                            }
                        }
                        return@launch
                    }

                    // Fallback to JNI when localApiUrl is unavailable
                    val res = withContext(Dispatchers.IO) {
                        runCatching {
                            val raw = P2pForegroundService.withActiveHandle { h ->
                                P2pNative.nativeFsDownloadPeer(h, hostId, remotePath, partFile.absolutePath)
                            } ?: error("直连隧道已断开")
                            if (TransferManager.isStopped(recId)) throw TransferInterruptedException()
                            val tr = P2pJsonParser.parseTransfer(raw)
                            if (tr.ok && partFile.exists()) {
                                val size = partFile.length()
                                val saved = saveFileToDownloads(appContext, partFile, fileName)
                                runCatching { partFile.delete() }
                                Triple(tr, saved, size)
                            } else {
                                Triple(tr, null, 0L)
                            }
                        }
                    }
                    if (res.exceptionOrNull() is TransferInterruptedException || TransferManager.isStopped(recId)) {
                        if (TransferManager.isCanceled(recId)) {
                            runCatching { partFile.delete() }
                        }
                        return@launch
                    }
                    res.onSuccess { (tr, saved, sizeBytes) ->
                        if (tr.ok && saved != null) {
                            val accepted = TransferManager.update(
                                id = recId,
                                statusText = TransferStatus.COMPLETED,
                                detail = "${formatBytes(sizeBytes)} · ${saved.displayLabel}",
                                progressPct = 100,
                                speedText = "",
                                bytesDone = sizeBytes,
                                totalBytes = sizeBytes,
                                speedBytesPerSec = 0L,
                                savedUriString = saved.uri?.toString(),
                                savedMimeType = saved.mimeType
                            )
                            if (accepted) {
                                withContext(Dispatchers.Main) {
                                    onNotify("已拉取 $fileName 至 ${saved.displayLabel}", false)
                                }
                            }
                        } else {
                            val errText = UserFacingMessages.transferErrorToChinese(tr.error, tr.errorCode)
                            val accepted = TransferManager.update(recId, TransferStatus.FAILED, errText, null, "")
                            if (accepted) {
                                withContext(Dispatchers.Main) { onNotify("拉取失败：$errText", true) }
                            }
                        }
                    }.onFailure { err ->
                        val msg = UserFacingMessages.transferErrorToChinese(err.message, null)
                        val accepted = TransferManager.update(recId, TransferStatus.FAILED, msg, null, "")
                        if (accepted) {
                            withContext(Dispatchers.Main) { onNotify("拉取失败：$msg", true) }
                        }
                    }
                }
            }
        } else {
            onNotify("尚未建立直连隧道，请先开启应急文件代理", true)
        }
    }

    val handlePickedUris: (List<Uri>) -> Unit = { uris ->
        if (uris.isNotEmpty()) {
            val appContext = context.applicationContext
            val prepared = uris.map { uri ->
                val rawName = queryDisplayName(appContext, uri) ?: "upload_${System.currentTimeMillis()}"
                val cleaned = rawName.replace('/', '_').replace('\\', '_').trim()
                val safe = if (cleaned.isBlank() || cleaned == "." || cleaned == "..") {
                    "upload_${System.currentTimeMillis()}"
                } else {
                    cleaned
                }
                uri to safe
            }
            val existingNamesLower = if (browsingPath != null) {
                entries.map { it.name.trim().lowercase(Locale.US) }.toSet()
            } else {
                emptySet()
            }
            val hasConflict = existingNamesLower.isNotEmpty() &&
                prepared.any { (_, name) -> name.lowercase(Locale.US) in existingNamesLower }
            if (hasConflict) {
                pendingUploadConflict = prepared
            } else {
                prepared.forEach { (uri, name) -> enqueueUploadUri(uri, name) }
            }
        }
    }

    val galleryPicker = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.PickMultipleVisualMedia(50)
    ) { uris ->
        handlePickedUris(uris)
    }
    val filePicker = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenMultipleDocuments()
    ) { uris ->
        handlePickedUris(uris)
    }

    val activeBrowsePath = browsingPath
    if (activeBrowsePath == null) {
        // ========================================================
        // Page 1: File Manager Home View
        // ========================================================
        Column(modifier = Modifier.fillMaxSize()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(start = 18.dp, end = 8.dp, top = 16.dp, bottom = 6.dp),
                verticalAlignment = Alignment.CenterVertically
            ) {
                Column(modifier = Modifier.weight(1f)) {
                    Text("文件传输", fontSize = 24.sp, fontWeight = FontWeight.Bold, color = D1InkPrimary)
                    Text(
                        text = when (activeChannel) {
                            "direct" -> if (isDirectConnected) "直连已通 · 当前目标: $hostDisplayName" else "直连未就绪 · 当前目标: $hostDisplayName"
                            "proxy" -> "应急代理 · 当前目标: $hostDisplayName"
                            else -> "未直连 · 当前目标: $hostDisplayName"
                        },
                        fontSize = 12.sp,
                        color = D1InkSecondary
                    )
                }
                IconButton(
                    onClick = loadRootsAndShortcuts,
                    enabled = !isLoadingRoots
                ) {
                    if (isLoadingRoots) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(18.dp),
                            strokeWidth = 2.dp,
                            color = D1Cobalt
                        )
                    } else {
                        Icon(Icons.Rounded.Refresh, contentDescription = "刷新", tint = D1InkSecondary)
                    }
                }
            }

            // 3-pill Channel Switcher: 自动 / 直连 / 应急代理
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 16.dp, vertical = 4.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically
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
                        border = BorderStroke(1.dp, D1AmberBorder)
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

            PullToRefreshBox(
                isRefreshing = isLoadingRoots,
                onRefresh = loadRootsAndShortcuts,
                modifier = Modifier.fillMaxSize()
            ) {
                LazyColumn(
                    modifier = Modifier.fillMaxSize(),
                    contentPadding = PaddingValues(horizontal = 16.dp, vertical = 10.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp)
                ) {
                if (activeChannel == "none" || activeChannel == "proxy_disabled") {
                    item {
                        val hostLink = activeHost?.let { findSelfStatusLink(status, it.deviceId) }
                        val hostBadge = resolveHostLinkDisplay(activeHost?.online == true, hostLink, null)
                        PlainConnectionDiagnosticsCard(
                            hostName = hostDisplayName,
                            phaseDetail = hostBadge.phaseDetail,
                            natType = activeHost?.natType.orEmpty(),
                            isThirdPartyVpnActive = isThirdPartyVpnActive,
                            isPunching = hostBadge.isPunching,
                            isReconnecting = isReconnecting,
                            allowFileProxy = networkConfig.allowFileProxy,
                            onRetryDirect = {
                                if (activeHostKey.isNotBlank()) onRetryDirect(activeHostKey)
                            },
                            onSwitchToProxyFiles = {
                                if (networkConfig.allowFileProxy) {
                                    channelMode = "proxy"
                                    loadRootsAndShortcuts()
                                } else {
                                    onEnableFileProxy {
                                        channelMode = "proxy"
                                        loadRootsAndShortcuts()
                                    }
                                }
                            }
                        )
                    }
                } else if (activeChannel == "direct" && !isDirectConnected) {
                    item {
                        val hostLink = activeHost?.let { findSelfStatusLink(status, it.deviceId) }
                        val hostBadge = resolveHostLinkDisplay(activeHost?.online == true, hostLink, null)
                        PlainConnectionDiagnosticsCard(
                            hostName = hostDisplayName,
                            phaseDetail = hostBadge.phaseDetail,
                            natType = activeHost?.natType.orEmpty(),
                            isThirdPartyVpnActive = isThirdPartyVpnActive,
                            isPunching = hostBadge.isPunching,
                            isReconnecting = isReconnecting,
                            allowFileProxy = networkConfig.allowFileProxy,
                            onRetryDirect = {
                                if (activeHostKey.isNotBlank()) onRetryDirect(activeHostKey)
                            },
                            onSwitchToProxyFiles = {
                                if (networkConfig.allowFileProxy) {
                                    channelMode = "proxy"
                                    loadRootsAndShortcuts()
                                } else {
                                    onEnableFileProxy {
                                        channelMode = "proxy"
                                        loadRootsAndShortcuts()
                                    }
                                }
                            }
                        )
                    }
                }

                // Per-host custom default home directory card
                defaultHomeDir?.takeIf { it.isNotBlank() }?.let { homeDirPath ->
                    item {
                        Surface(
                            shape = RoundedCornerShape(16.dp),
                            color = D1CobaltSoft,
                            border = BorderStroke(0.5.dp, D1CobaltBorder),
                            modifier = Modifier
                                .fillMaxWidth()
                                .clickable { openFolder(homeDirPath) }
                        ) {
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(horizontal = 14.dp, vertical = 12.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp)
                            ) {
                                Surface(
                                    shape = RoundedCornerShape(10.dp),
                                    color = D1Cobalt,
                                    modifier = Modifier.size(36.dp)
                                ) {
                                    Box(contentAlignment = Alignment.Center) {
                                        Icon(
                                            imageVector = Icons.Rounded.Home,
                                            contentDescription = null,
                                            tint = Color.White,
                                            modifier = Modifier.size(20.dp)
                                        )
                                    }
                                }
                                Column(modifier = Modifier.weight(1f)) {
                                    Text(
                                        text = "进入我的主目录",
                                        fontSize = 14.sp,
                                        fontWeight = FontWeight.SemiBold,
                                        color = D1InkPrimary
                                    )
                                    Text(
                                        text = homeDirPath,
                                        fontSize = 11.sp,
                                        color = D1Cobalt,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis
                                    )
                                }
                                TextButton(
                                    onClick = {
                                        if (activeHostKey.isNotBlank()) {
                                            bindStore.clearDefaultHomeDir(activeHostKey)
                                            defaultHomeDir = null
                                            onNotify("已重置默认主目录", false)
                                        }
                                    },
                                    contentPadding = PaddingValues(horizontal = 8.dp, vertical = 2.dp)
                                ) {
                                    Text("重置", fontSize = 11.sp, color = D1InkSecondary)
                                }
                                Icon(
                                    imageVector = Icons.Rounded.ChevronRight,
                                    contentDescription = null,
                                    tint = D1Cobalt
                                )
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
                                label = "上传相册",
                                onClick = {
                                    galleryPicker.launch(
                                        PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageAndVideo)
                                    )
                                }
                            )
                            CircularCobaltAction(
                                icon = Icons.Rounded.UploadFile,
                                label = "上传文件",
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

                // 全部磁盘 / 根目录 (dynamically loaded real roots in BOTH direct & proxy modes)
                item {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 4.dp),
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Text(
                            text = "全部磁盘 / 根目录",
                            fontSize = 13.sp,
                            fontWeight = FontWeight.SemiBold,
                            color = D1InkSecondary,
                            modifier = Modifier.weight(1f)
                        )
                        if (isLoadingRoots) {
                            CircularProgressIndicator(
                                modifier = Modifier.size(14.dp),
                                strokeWidth = 2.dp,
                                color = D1Cobalt
                            )
                        } else if (diskRoots.isNotEmpty()) {
                            Text(
                                text = "${diskRoots.size} 个",
                                fontSize = 11.sp,
                                color = D1InkMuted,
                                style = TnumStyle
                            )
                        }
                    }
                }
                item {
                    D1SurfaceCard {
                        when {
                            isLoadingRoots && diskRoots.isEmpty() -> {
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .padding(16.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(10.dp)
                                ) {
                                    CircularProgressIndicator(
                                        modifier = Modifier.size(18.dp),
                                        strokeWidth = 2.dp,
                                        color = D1Cobalt
                                    )
                                    Text(
                                        text = "正在探测远端全部磁盘与根目录...",
                                        fontSize = 12.sp,
                                        color = D1InkSecondary
                                    )
                                }
                            }
                            rootsError != null && diskRoots.isEmpty() -> {
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .padding(14.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(10.dp)
                                ) {
                                    Icon(Icons.Rounded.WarningAmber, contentDescription = null, tint = D1Amber, modifier = Modifier.size(18.dp))
                                    Text(
                                        text = rootsError ?: "加载磁盘列表失败",
                                        fontSize = 12.sp,
                                        color = D1InkSecondary,
                                        modifier = Modifier.weight(1f)
                                    )
                                    TextButton(onClick = loadRootsAndShortcuts) {
                                        Text("重试", fontSize = 12.sp, color = D1Cobalt)
                                    }
                                }
                            }
                            diskRoots.isEmpty() -> {
                                Text(
                                    text = if (activeChannel == "direct" && !isDirectConnected) {
                                        "等待直连隧道建立后自动读取远端磁盘"
                                    } else {
                                        "暂无可用磁盘根目录，可点击右上角刷新重试"
                                    },
                                    fontSize = 12.sp,
                                    color = D1InkMuted,
                                    modifier = Modifier.padding(16.dp)
                                )
                            }
                            else -> {
                                Column {
                                    diskRoots.forEachIndexed { idx, root ->
                                        val rootLabel = when {
                                            root == "/" -> "根目录 (/)"
                                            root == "/storage/emulated/0" -> "手机存储 ($root)"
                                            root.length in 2..3 && root[1] == ':' -> "本地磁盘 (${root.trimEnd('\\')})"
                                            else -> "根目录 ($root)"
                                        }
                                        Row(
                                            modifier = Modifier
                                                .fillMaxWidth()
                                                .clickable { openFolder(root) }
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
                                                        imageVector = Icons.Rounded.Storage,
                                                        contentDescription = null,
                                                        tint = D1Cobalt,
                                                        modifier = Modifier.size(18.dp)
                                                    )
                                                }
                                            }
                                            Column(modifier = Modifier.weight(1f)) {
                                                Text(
                                                    text = rootLabel,
                                                    fontSize = 14.sp,
                                                    fontWeight = FontWeight.Medium,
                                                    color = D1InkPrimary
                                                )
                                                Text(
                                                    text = root,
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
                                        if (idx < diskRoots.lastIndex) {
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
                    }
                }

                // 自定义收藏快捷目录
                if (customShortcuts.isNotEmpty()) {
                    item {
                        Text(
                            text = "已收藏快捷目录",
                            fontSize = 13.sp,
                            fontWeight = FontWeight.SemiBold,
                            color = D1InkSecondary,
                            modifier = Modifier.padding(horizontal = 4.dp)
                        )
                    }
                    item {
                        D1SurfaceCard {
                            LazyRow(
                                contentPadding = PaddingValues(horizontal = 12.dp, vertical = 10.dp),
                                horizontalArrangement = Arrangement.spacedBy(8.dp)
                            ) {
                                items(customShortcuts, key = { it.path }) { sc ->
                                    Surface(
                                        shape = RoundedCornerShape(999.dp),
                                        color = D1AmberSoft,
                                        border = BorderStroke(1.dp, D1AmberBorder),
                                        modifier = Modifier.clickable {
                                            if (isEditingShortcuts) {
                                                renamingShortcutTarget = sc to true
                                            } else {
                                                openFolder(sc.path)
                                            }
                                        }
                                    ) {
                                        Row(
                                            modifier = Modifier.padding(start = 10.dp, end = 6.dp, top = 6.dp, bottom = 6.dp),
                                            verticalAlignment = Alignment.CenterVertically,
                                            horizontalArrangement = Arrangement.spacedBy(4.dp)
                                        ) {
                                            Icon(
                                                imageVector = Icons.Rounded.Star,
                                                contentDescription = null,
                                                tint = D1Amber,
                                                modifier = Modifier.size(14.dp)
                                            )
                                            Text(
                                                text = sc.label.ifBlank { sc.path },
                                                fontSize = 12.sp,
                                                fontWeight = FontWeight.Medium,
                                                color = D1InkPrimary,
                                                maxLines = 1,
                                                overflow = TextOverflow.Ellipsis
                                            )
                                            if (isEditingShortcuts) {
                                                Box(
                                                    modifier = Modifier
                                                        .size(18.dp)
                                                        .clip(CircleShape)
                                                        .clickable {
                                                            renamingShortcutTarget = sc to true
                                                        },
                                                    contentAlignment = Alignment.Center
                                                ) {
                                                    Icon(
                                                        imageVector = Icons.Rounded.Edit,
                                                        contentDescription = "重命名收藏",
                                                        tint = D1Cobalt,
                                                        modifier = Modifier.size(12.dp)
                                                    )
                                                }
                                            }
                                            Box(
                                                modifier = Modifier
                                                    .size(18.dp)
                                                    .clip(CircleShape)
                                                    .clickable {
                                                        customShortcuts = bindStore.removeCustomShortcut(activeHostKey, sc.path)
                                                        onNotify("已移除快捷目录「${sc.label}」", false)
                                                    },
                                                contentAlignment = Alignment.Center
                                            ) {
                                                Icon(
                                                    imageVector = Icons.Rounded.Close,
                                                    contentDescription = "移除收藏",
                                                    tint = D1InkSecondary,
                                                    modifier = Modifier.size(13.dp)
                                                )
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                // 常用快捷目录 (dynamically discovered in BOTH direct & proxy modes, editable per device)
                item {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween
                    ) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            Text(
                                text = "常用快捷目录",
                                fontSize = 13.sp,
                                fontWeight = FontWeight.SemiBold,
                                color = D1InkSecondary
                            )
                            if (hiddenShortcuts.isNotEmpty()) {
                                Surface(
                                    shape = RoundedCornerShape(999.dp),
                                    color = D1AmberSoft,
                                    border = BorderStroke(0.5.dp, D1AmberBorder)
                                ) {
                                    Text(
                                        text = "已隐藏 ${hiddenShortcuts.size}",
                                        fontSize = 10.sp,
                                        fontWeight = FontWeight.Medium,
                                        color = D1Amber,
                                        modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp)
                                    )
                                }
                            }
                        }
                        if (activeHostKey.isNotBlank()) {
                            Surface(
                                shape = RoundedCornerShape(999.dp),
                                color = if (isEditingShortcuts) D1CobaltSoft else D1Card,
                                border = BorderStroke(
                                    0.75.dp,
                                    if (isEditingShortcuts) D1CobaltBorder else D1Border
                                ),
                                modifier = Modifier.clickable { isEditingShortcuts = !isEditingShortcuts }
                            ) {
                                Text(
                                    text = if (isEditingShortcuts) "完成" else "编辑",
                                    fontSize = 11.sp,
                                    fontWeight = FontWeight.SemiBold,
                                    color = if (isEditingShortcuts) D1Cobalt else D1InkSecondary,
                                    modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp)
                                )
                            }
                        }
                    }
                }
                item {
                    val hasShortcutCustomizations = hiddenShortcuts.isNotEmpty() ||
                        shortcutPrefs.hiddenPaths.isNotEmpty() ||
                        shortcutPrefs.labelOverrides.isNotEmpty() ||
                        shortcutPrefs.orderedPaths.isNotEmpty()

                    D1SurfaceCard {
                        Column {
                            if (visibleShortcuts.isEmpty()) {
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .padding(16.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.SpaceBetween
                                ) {
                                    Text(
                                        text = when {
                                            hiddenShortcuts.isNotEmpty() ->
                                                "已隐藏全部 ${hiddenShortcuts.size} 个默认快捷目录，点击「编辑」可恢复或自定义添加"
                                            isLoadingRoots -> "正在探测常用快捷目录..."
                                            else -> "暂无快捷目录，请从上方「全部磁盘 / 根目录」进入浏览或点击「编辑」手动添加"
                                        },
                                        fontSize = 12.sp,
                                        color = D1InkMuted,
                                        modifier = Modifier.weight(1f)
                                    )
                                    if (!isEditingShortcuts && hiddenShortcuts.isNotEmpty()) {
                                        TextButton(
                                            onClick = { isEditingShortcuts = true },
                                            contentPadding = PaddingValues(horizontal = 8.dp, vertical = 4.dp)
                                        ) {
                                            Text("管理", fontSize = 12.sp, color = D1Cobalt, fontWeight = FontWeight.SemiBold)
                                        }
                                    }
                                }
                            } else {
                                visibleShortcuts.forEachIndexed { idx, sc ->
                                    val icon = when (sc.kind.lowercase(Locale.US)) {
                                        "downloads" -> Icons.Rounded.Download
                                        "desktop" -> Icons.Rounded.DesktopWindows
                                        "documents" -> Icons.Rounded.Description
                                        "pictures" -> Icons.Rounded.Image
                                        "tmp" -> Icons.Rounded.FolderOpen
                                        else -> Icons.Rounded.Folder
                                    }
                                    Row(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .clickable(enabled = !isEditingShortcuts) { openFolder(sc.path) }
                                            .padding(horizontal = 14.dp, vertical = if (isEditingShortcuts) 10.dp else 12.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(10.dp)
                                    ) {
                                        Surface(
                                            shape = RoundedCornerShape(10.dp),
                                            color = D1CobaltSoft,
                                            modifier = Modifier.size(34.dp)
                                        ) {
                                            Box(contentAlignment = Alignment.Center) {
                                                Icon(
                                                    imageVector = icon,
                                                    contentDescription = null,
                                                    tint = D1Cobalt,
                                                    modifier = Modifier.size(18.dp)
                                                )
                                            }
                                        }
                                        Column(modifier = Modifier.weight(1f)) {
                                            Text(
                                                text = sc.label.ifBlank { sc.path },
                                                fontSize = 14.sp,
                                                fontWeight = FontWeight.Medium,
                                                color = D1InkPrimary,
                                                maxLines = 1,
                                                overflow = TextOverflow.Ellipsis
                                            )
                                            Text(
                                                text = sc.path,
                                                fontSize = 11.sp,
                                                color = D1InkMuted,
                                                maxLines = 1,
                                                overflow = TextOverflow.Ellipsis
                                            )
                                        }
                                        if (isEditingShortcuts) {
                                            Row(
                                                verticalAlignment = Alignment.CenterVertically,
                                                horizontalArrangement = Arrangement.spacedBy(2.dp)
                                            ) {
                                                IconButton(
                                                    onClick = {
                                                        val nextOrder = moveShortcutOrder(visibleShortcuts, idx, idx - 1)
                                                        val nextPrefs = shortcutPrefs.copy(orderedPaths = nextOrder)
                                                        shortcutPrefs = nextPrefs
                                                        bindStore.saveShortcutPrefs(activeHostKey, nextPrefs)
                                                    },
                                                    enabled = idx > 0,
                                                    modifier = Modifier.size(30.dp)
                                                ) {
                                                    Icon(
                                                        imageVector = Icons.Rounded.ArrowUpward,
                                                        contentDescription = "上移",
                                                        tint = if (idx > 0) D1InkSecondary else D1Border,
                                                        modifier = Modifier.size(16.dp)
                                                    )
                                                }
                                                IconButton(
                                                    onClick = {
                                                        val nextOrder = moveShortcutOrder(visibleShortcuts, idx, idx + 1)
                                                        val nextPrefs = shortcutPrefs.copy(orderedPaths = nextOrder)
                                                        shortcutPrefs = nextPrefs
                                                        bindStore.saveShortcutPrefs(activeHostKey, nextPrefs)
                                                    },
                                                    enabled = idx < visibleShortcuts.lastIndex,
                                                    modifier = Modifier.size(30.dp)
                                                ) {
                                                    Icon(
                                                        imageVector = Icons.Rounded.ArrowDownward,
                                                        contentDescription = "下移",
                                                        tint = if (idx < visibleShortcuts.lastIndex) D1InkSecondary else D1Border,
                                                        modifier = Modifier.size(16.dp)
                                                    )
                                                }
                                                IconButton(
                                                    onClick = { renamingShortcutTarget = sc to false },
                                                    modifier = Modifier.size(30.dp)
                                                ) {
                                                    Icon(
                                                        imageVector = Icons.Rounded.Edit,
                                                        contentDescription = "重命名",
                                                        tint = D1Cobalt,
                                                        modifier = Modifier.size(16.dp)
                                                    )
                                                }
                                                IconButton(
                                                    onClick = {
                                                        val normKey = normalizeShortcutPathKey(sc.path)
                                                        if (normKey.isNotEmpty()) {
                                                            val nextPrefs = shortcutPrefs.copy(
                                                                hiddenPaths = shortcutPrefs.hiddenPaths + normKey
                                                            )
                                                            shortcutPrefs = nextPrefs
                                                            bindStore.saveShortcutPrefs(activeHostKey, nextPrefs)
                                                            onNotify("已隐藏快捷目录「${sc.label}」", false)
                                                        }
                                                    },
                                                    modifier = Modifier.size(30.dp)
                                                ) {
                                                    Icon(
                                                        imageVector = Icons.Rounded.DeleteOutline,
                                                        contentDescription = "隐藏",
                                                        tint = D1Danger,
                                                        modifier = Modifier.size(16.dp)
                                                    )
                                                }
                                            }
                                        } else {
                                            Icon(
                                                imageVector = Icons.Rounded.ChevronRight,
                                                contentDescription = null,
                                                tint = D1InkMuted
                                            )
                                        }
                                    }
                                    if (idx < visibleShortcuts.lastIndex) {
                                        HorizontalDivider(
                                            color = D1Border,
                                            thickness = 0.5.dp,
                                            modifier = Modifier.padding(start = 60.dp)
                                        )
                                    }
                                }
                            }

                            if (isEditingShortcuts) {
                                HorizontalDivider(color = D1Border, thickness = 0.5.dp)
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .padding(horizontal = 12.dp, vertical = 10.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                                ) {
                                    OutlinedButton(
                                        onClick = { showAddCustomShortcutDialog = true },
                                        shape = RoundedCornerShape(10.dp),
                                        border = BorderStroke(1.dp, D1CobaltBorder),
                                        contentPadding = PaddingValues(horizontal = 10.dp, vertical = 7.dp),
                                        modifier = Modifier.weight(1f)
                                    ) {
                                        Icon(
                                            imageVector = Icons.Rounded.Add,
                                            contentDescription = null,
                                            tint = D1Cobalt,
                                            modifier = Modifier.size(16.dp)
                                        )
                                        Spacer(Modifier.width(4.dp))
                                        Text(
                                            text = "+ 添加自定义快捷目录",
                                            fontSize = 12.sp,
                                            color = D1Cobalt,
                                            fontWeight = FontWeight.SemiBold,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis
                                        )
                                    }
                                    if (hasShortcutCustomizations) {
                                        OutlinedButton(
                                            onClick = {
                                                bindStore.clearShortcutPrefs(activeHostKey)
                                                shortcutPrefs = HostShortcutPrefs()
                                                onNotify("已恢复默认快捷目录", false)
                                            },
                                            shape = RoundedCornerShape(10.dp),
                                            border = BorderStroke(1.dp, D1Border),
                                            contentPadding = PaddingValues(horizontal = 10.dp, vertical = 7.dp)
                                        ) {
                                            Icon(
                                                imageVector = Icons.Rounded.RestartAlt,
                                                contentDescription = null,
                                                tint = D1InkSecondary,
                                                modifier = Modifier.size(15.dp)
                                            )
                                            Spacer(Modifier.width(3.dp))
                                            Text("恢复默认", fontSize = 12.sp, color = D1InkSecondary)
                                        }
                                    }
                                }

                                if (hiddenShortcuts.isNotEmpty()) {
                                    HorizontalDivider(color = D1Border, thickness = 0.5.dp)
                                    Text(
                                        text = "已隐藏的默认目录",
                                        fontSize = 11.sp,
                                        fontWeight = FontWeight.SemiBold,
                                        color = D1InkMuted,
                                        modifier = Modifier.padding(start = 14.dp, end = 14.dp, top = 10.dp, bottom = 4.dp)
                                    )
                                    hiddenShortcuts.forEachIndexed { hIdx, hiddenSc ->
                                        Row(
                                            modifier = Modifier
                                                .fillMaxWidth()
                                                .padding(horizontal = 14.dp, vertical = 8.dp),
                                            verticalAlignment = Alignment.CenterVertically,
                                            horizontalArrangement = Arrangement.spacedBy(10.dp)
                                        ) {
                                            Column(modifier = Modifier.weight(1f)) {
                                                Text(
                                                    text = hiddenSc.label.ifBlank { hiddenSc.path },
                                                    fontSize = 13.sp,
                                                    color = D1InkSecondary,
                                                    maxLines = 1,
                                                    overflow = TextOverflow.Ellipsis
                                                )
                                                Text(
                                                    text = hiddenSc.path,
                                                    fontSize = 11.sp,
                                                    color = D1InkMuted,
                                                    maxLines = 1,
                                                    overflow = TextOverflow.Ellipsis
                                                )
                                            }
                                            OutlinedButton(
                                                onClick = {
                                                    val normKey = normalizeShortcutPathKey(hiddenSc.path)
                                                    val nextPrefs = shortcutPrefs.copy(
                                                        hiddenPaths = shortcutPrefs.hiddenPaths.filterNot {
                                                            normalizeShortcutPathKey(it) == normKey
                                                        }.toSet()
                                                    )
                                                    shortcutPrefs = nextPrefs
                                                    bindStore.saveShortcutPrefs(activeHostKey, nextPrefs)
                                                    onNotify("已恢复快捷目录「${hiddenSc.label}」", false)
                                                },
                                                shape = RoundedCornerShape(8.dp),
                                                border = BorderStroke(0.75.dp, D1CobaltBorder),
                                                contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp)
                                            ) {
                                                Text(
                                                    text = "恢复",
                                                    fontSize = 11.sp,
                                                    color = D1Cobalt,
                                                    fontWeight = FontWeight.SemiBold
                                                )
                                            }
                                        }
                                        if (hIdx < hiddenShortcuts.lastIndex) {
                                            HorizontalDivider(
                                                color = D1Border,
                                                thickness = 0.5.dp,
                                                modifier = Modifier.padding(start = 14.dp)
                                            )
                                        }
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
                        TransferRecordCard(rec = rec)
                    }
                }
                }
            }
        }
    } else {
        // ========================================================
        // Page 2: Dedicated Full-Screen Folder Browser Page
        // ========================================================
        val pathIsWindows = isPathWindows(activeBrowsePath, isWindowsHost)
        val crumbs = remember(activeBrowsePath, pathIsWindows) {
            buildPathBreadcrumbs(activeBrowsePath, pathIsWindows)
        }
        val isRootLevel = isTopLevelRoot(activeBrowsePath, diskRoots, isWindowsHost)

        Column(modifier = Modifier.fillMaxSize()) {
            // Top bar: 返回主页 + 上一级 + Folder Title + Refresh
            Surface(color = D1Card, shadowElevation = 1.dp) {
                Column {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 8.dp, vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(4.dp)
                    ) {
                        TextButton(
                            onClick = {
                                browsingPath = null
                                navBackStack = emptyList()
                                entries = emptyList()
                                browserError = null
                                isReconnectingHint = false
                            },
                            contentPadding = PaddingValues(horizontal = 8.dp, vertical = 6.dp)
                        ) {
                            Icon(
                                imageVector = Icons.Rounded.Home,
                                contentDescription = "返回主页",
                                tint = D1Cobalt,
                                modifier = Modifier.size(18.dp)
                            )
                            Spacer(Modifier.width(4.dp))
                            Text("返回主页", fontSize = 12.sp, color = D1Cobalt, fontWeight = FontWeight.SemiBold)
                        }
                        OutlinedButton(
                            onClick = {
                                if (isRootLevel) {
                                    browsingPath = null
                                    navBackStack = emptyList()
                                    entries = emptyList()
                                    browserError = null
                                    isReconnectingHint = false
                                } else {
                                    openFolder(parentPath(activeBrowsePath, pathIsWindows), pushHistory = true)
                                }
                            },
                            enabled = !isLoadingDir,
                            shape = RoundedCornerShape(10.dp),
                            border = BorderStroke(1.dp, D1Border),
                            contentPadding = PaddingValues(horizontal = 8.dp, vertical = 6.dp)
                        ) {
                            Icon(
                                imageVector = Icons.Rounded.SubdirectoryArrowLeft,
                                contentDescription = "上一级",
                                tint = D1InkPrimary,
                                modifier = Modifier.size(16.dp)
                            )
                            Spacer(Modifier.width(3.dp))
                            Text("上一级", fontSize = 12.sp, color = D1InkPrimary)
                        }
                        Spacer(Modifier.weight(1f))
                        val currentNormKey = remember(activeBrowsePath) { normalizeCustomShortcutKey(activeBrowsePath) }
                        val isHomeDir = remember(defaultHomeDir, currentNormKey) {
                            !defaultHomeDir.isNullOrBlank() && normalizeCustomShortcutKey(defaultHomeDir.orEmpty()) == currentNormKey
                        }
                        Surface(
                            shape = RoundedCornerShape(999.dp),
                            color = if (isHomeDir) D1CobaltSoft else D1Canvas,
                            border = BorderStroke(0.5.dp, if (isHomeDir) D1CobaltBorder else D1Border),
                            modifier = Modifier.clickable {
                                if (activeHostKey.isNotBlank()) {
                                    if (isHomeDir) {
                                        bindStore.clearDefaultHomeDir(activeHostKey)
                                        defaultHomeDir = null
                                        onNotify("已取消默认主目录", false)
                                    } else {
                                        bindStore.saveDefaultHomeDir(activeHostKey, activeBrowsePath)
                                        defaultHomeDir = activeBrowsePath
                                        onNotify("已设为当前主机主目录", false)
                                    }
                                }
                            }
                        ) {
                            Text(
                                text = if (isHomeDir) "★ 主目录" else "设为主目录",
                                fontSize = 10.sp,
                                fontWeight = FontWeight.SemiBold,
                                color = if (isHomeDir) D1Cobalt else D1InkSecondary,
                                modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp)
                            )
                        }
                        val isPinned = remember(customShortcuts, currentNormKey) {
                            customShortcuts.any { normalizeCustomShortcutKey(it.path) == currentNormKey }
                        }
                        Surface(
                            shape = RoundedCornerShape(999.dp),
                            color = if (isPinned) D1AmberSoft else D1Canvas,
                            border = BorderStroke(0.75.dp, if (isPinned) D1AmberBorder else D1Border),
                            modifier = Modifier.clickable {
                                if (activeHostKey.isNotBlank()) {
                                    if (isPinned) {
                                        customShortcuts = bindStore.removeCustomShortcut(activeHostKey, activeBrowsePath)
                                        onNotify("已取消收藏快捷目录", false)
                                    } else {
                                        val label = activeBrowsePath.trimEnd('/', '\\')
                                            .substringAfterLast('/')
                                            .substringAfterLast('\\')
                                            .ifBlank { activeBrowsePath }
                                        customShortcuts = bindStore.addCustomShortcut(activeHostKey, activeBrowsePath, label)
                                        onNotify("已收藏「$label」到快捷目录", false)
                                    }
                                }
                            }
                        ) {
                            Row(
                                modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(3.dp)
                            ) {
                                Icon(
                                    imageVector = if (isPinned) Icons.Rounded.Star else Icons.Rounded.StarBorder,
                                    contentDescription = if (isPinned) "已收藏" else "收藏快捷",
                                    tint = if (isPinned) D1Amber else D1InkSecondary,
                                    modifier = Modifier.size(13.dp)
                                )
                                Text(
                                    text = if (isPinned) "★ 已收藏" else "★ 快捷",
                                    fontSize = 10.sp,
                                    fontWeight = FontWeight.SemiBold,
                                    color = if (isPinned) D1Amber else D1InkSecondary
                                )
                            }
                        }
                        Surface(
                            shape = RoundedCornerShape(999.dp),
                            color = if (activeChannel == "proxy") D1AmberSoft else D1CobaltSoft
                        ) {
                            Text(
                                text = if (activeChannel == "proxy") "应急代理" else "直连",
                                fontSize = 10.sp,
                                fontWeight = FontWeight.SemiBold,
                                color = if (activeChannel == "proxy") D1Amber else D1Cobalt,
                                modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp)
                            )
                        }
                        IconButton(
                            onClick = { reloadCurrentFolderSilent(activeBrowsePath) },
                            enabled = !isLoadingDir && !isSilentRefreshing && !isMutatingFs
                        ) {
                            if (isLoadingDir || isSilentRefreshing) {
                                CircularProgressIndicator(
                                    modifier = Modifier.size(18.dp),
                                    strokeWidth = 2.dp,
                                    color = D1Cobalt
                                )
                            } else {
                                Icon(Icons.Rounded.Refresh, contentDescription = "刷新", tint = D1InkSecondary)
                            }
                        }
                    }

                    // Interactive Breadcrumb Chips
                    LazyRow(
                        contentPadding = PaddingValues(horizontal = 12.dp, vertical = 4.dp),
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        item {
                            Surface(
                                shape = RoundedCornerShape(8.dp),
                                color = D1Canvas,
                                border = BorderStroke(0.75.dp, D1Border),
                                modifier = Modifier.clickable {
                                    browsingPath = null
                                    navBackStack = emptyList()
                                    entries = emptyList()
                                    browserError = null
                                    isReconnectingHint = false
                                }
                            ) {
                                Text(
                                    text = hostDisplayName,
                                    fontSize = 11.sp,
                                    color = D1InkSecondary,
                                    fontWeight = FontWeight.Medium,
                                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp)
                                )
                            }
                        }
                        items(crumbs.size) { idx ->
                            val crumb = crumbs[idx]
                            val isLast = idx == crumbs.lastIndex
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(4.dp)
                            ) {
                                Icon(
                                    imageVector = Icons.Rounded.ChevronRight,
                                    contentDescription = null,
                                    tint = D1InkMuted,
                                    modifier = Modifier.size(14.dp)
                                )
                                Surface(
                                    shape = RoundedCornerShape(8.dp),
                                    color = if (isLast) D1CobaltSoft else D1Canvas,
                                    border = BorderStroke(0.75.dp, if (isLast) D1CobaltBorder else D1Border),
                                    modifier = Modifier.clickable(enabled = !isLast && !isLoadingDir) {
                                        openFolder(crumb.path)
                                    }
                                ) {
                                    Text(
                                        text = crumb.label,
                                        fontSize = 11.sp,
                                        fontWeight = if (isLast) FontWeight.SemiBold else FontWeight.Normal,
                                        color = if (isLast) D1Cobalt else D1InkPrimary,
                                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp)
                                    )
                                }
                            }
                        }
                    }

                    if (isReconnectingHint) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .background(D1AmberSoft)
                                .padding(horizontal = 12.dp, vertical = 4.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp)
                        ) {
                            Icon(
                                imageVector = Icons.Rounded.WarningAmber,
                                contentDescription = null,
                                tint = D1Amber,
                                modifier = Modifier.size(13.dp)
                            )
                            Text(
                                text = "正在重新连接… 当前展示已缓存目录内容",
                                fontSize = 11.sp,
                                color = D1Amber,
                                fontWeight = FontWeight.Medium
                            )
                        }
                    }

                    // Action Bar: Upload gallery + Upload file + New Folder + Item Count
                    LazyRow(
                        modifier = Modifier.fillMaxWidth(),
                        contentPadding = PaddingValues(horizontal = 12.dp, vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        item {
                            Button(
                                onClick = {
                                    galleryPicker.launch(
                                        PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageAndVideo)
                                    )
                                },
                                enabled = !isMutatingFs && (activeChannel == "proxy" || (activeChannel == "direct" && isDirectConnected)),
                                shape = RoundedCornerShape(10.dp),
                                colors = ButtonDefaults.buttonColors(containerColor = D1Cobalt),
                                contentPadding = PaddingValues(horizontal = 10.dp, vertical = 7.dp)
                            ) {
                                Icon(Icons.Rounded.PhotoLibrary, contentDescription = null, modifier = Modifier.size(15.dp))
                                Spacer(Modifier.width(4.dp))
                                Text("上传相册", fontSize = 12.sp, fontWeight = FontWeight.SemiBold)
                            }
                        }
                        item {
                            OutlinedButton(
                                onClick = { filePicker.launch(arrayOf("*/*")) },
                                enabled = !isMutatingFs && (activeChannel == "proxy" || (activeChannel == "direct" && isDirectConnected)),
                                shape = RoundedCornerShape(10.dp),
                                border = BorderStroke(1.dp, D1Cobalt),
                                contentPadding = PaddingValues(horizontal = 10.dp, vertical = 7.dp)
                            ) {
                                Icon(Icons.Rounded.UploadFile, contentDescription = null, tint = D1Cobalt, modifier = Modifier.size(15.dp))
                                Spacer(Modifier.width(4.dp))
                                Text("上传文件", fontSize = 12.sp, color = D1Cobalt, fontWeight = FontWeight.SemiBold)
                            }
                        }
                        item {
                            OutlinedButton(
                                onClick = { showMkdirDialog = true },
                                enabled = !isMutatingFs && (activeChannel == "proxy" || (activeChannel == "direct" && isDirectConnected)),
                                shape = RoundedCornerShape(10.dp),
                                border = BorderStroke(1.dp, D1Border),
                                contentPadding = PaddingValues(horizontal = 10.dp, vertical = 7.dp)
                            ) {
                                Icon(Icons.Rounded.CreateNewFolder, contentDescription = null, tint = D1Cobalt, modifier = Modifier.size(15.dp))
                                Spacer(Modifier.width(4.dp))
                                Text("新建文件夹", fontSize = 12.sp, color = D1InkPrimary)
                            }
                        }
                        if (browserMessage.isNotBlank()) {
                            item {
                                Text(
                                    text = browserMessage,
                                    fontSize = 11.sp,
                                    color = D1InkMuted,
                                    style = TnumStyle,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                    modifier = Modifier.padding(start = 4.dp)
                                )
                            }
                        }
                    }

                    if (isLoadingDir || isMutatingFs) {
                        LinearProgressIndicator(
                            modifier = Modifier
                                .fillMaxWidth()
                                .height(3.dp),
                            color = D1Cobalt,
                            trackColor = D1CobaltSoft
                        )
                    } else {
                        HorizontalDivider(color = D1Border, thickness = 0.5.dp)
                    }

                    // Compact Search + Sort + Type Filter Toolbar
                    val displayedEntries = remember(entries, typeFilter, searchQuery, sortField, sortAscending) {
                        filterAndSortFileEntries(
                            entries = entries,
                            typeFilter = typeFilter,
                            query = searchQuery,
                            sortField = sortField,
                            ascending = sortAscending
                        )
                    }
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .background(D1Card)
                            .padding(horizontal = 12.dp, vertical = 6.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp)
                    ) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp)
                        ) {
                            Surface(
                                shape = RoundedCornerShape(10.dp),
                                color = D1Canvas,
                                border = BorderStroke(0.5.dp, D1Border),
                                modifier = Modifier.weight(1f)
                            ) {
                                Row(
                                    modifier = Modifier.padding(horizontal = 10.dp, vertical = 7.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(6.dp)
                                ) {
                                    Icon(
                                        imageVector = Icons.Rounded.Search,
                                        contentDescription = null,
                                        tint = D1InkMuted,
                                        modifier = Modifier.size(15.dp)
                                    )
                                    Box(modifier = Modifier.weight(1f)) {
                                        if (searchQuery.isEmpty()) {
                                            Text(
                                                text = "搜索当前目录…",
                                                fontSize = 12.sp,
                                                color = D1InkMuted
                                            )
                                        }
                                        BasicTextField(
                                            value = searchQuery,
                                            onValueChange = { searchQuery = it },
                                            singleLine = true,
                                            textStyle = TextStyle(
                                                fontSize = 12.sp,
                                                color = D1InkPrimary
                                            ),
                                            modifier = Modifier.fillMaxWidth()
                                        )
                                    }
                                    if (searchQuery.isNotEmpty()) {
                                        Icon(
                                            imageVector = Icons.Rounded.Close,
                                            contentDescription = "清空搜索",
                                            tint = D1InkMuted,
                                            modifier = Modifier
                                                .size(14.dp)
                                                .clickable { searchQuery = "" }
                                        )
                                    }
                                }
                            }
                            Box {
                                Surface(
                                    shape = RoundedCornerShape(10.dp),
                                    color = D1Canvas,
                                    border = BorderStroke(0.5.dp, D1Border),
                                    modifier = Modifier.clickable { showSortMenu = true }
                                ) {
                                    Row(
                                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 7.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(3.dp)
                                    ) {
                                        Icon(
                                            imageVector = Icons.Rounded.Sort,
                                            contentDescription = "排序",
                                            tint = D1InkSecondary,
                                            modifier = Modifier.size(14.dp)
                                        )
                                        Text(
                                            text = sortField.label,
                                            fontSize = 11.sp,
                                            fontWeight = FontWeight.Medium,
                                            color = D1InkPrimary
                                        )
                                    }
                                }
                                DropdownMenu(
                                    expanded = showSortMenu,
                                    onDismissRequest = { showSortMenu = false },
                                    containerColor = D1Card
                                ) {
                                    FileSortField.entries.forEach { field ->
                                        DropdownMenuItem(
                                            text = {
                                                Text(
                                                    text = field.label,
                                                    fontSize = 13.sp,
                                                    fontWeight = if (sortField == field) FontWeight.SemiBold else FontWeight.Normal,
                                                    color = if (sortField == field) D1Cobalt else D1InkPrimary
                                                )
                                            },
                                            onClick = {
                                                sortField = field
                                                showSortMenu = false
                                            }
                                        )
                                    }
                                }
                            }
                            Surface(
                                shape = RoundedCornerShape(10.dp),
                                color = D1Canvas,
                                border = BorderStroke(0.5.dp, D1Border),
                                modifier = Modifier.clickable { sortAscending = !sortAscending }
                            ) {
                                Box(
                                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 7.dp),
                                    contentAlignment = Alignment.Center
                                ) {
                                    Icon(
                                        imageVector = if (sortAscending) Icons.Rounded.ArrowUpward else Icons.Rounded.ArrowDownward,
                                        contentDescription = if (sortAscending) "升序" else "降序",
                                        tint = D1Cobalt,
                                        modifier = Modifier.size(14.dp)
                                    )
                                }
                            }
                            Surface(
                                shape = RoundedCornerShape(10.dp),
                                color = if (isGridMode) D1CobaltSoft else D1Canvas,
                                border = BorderStroke(0.5.dp, if (isGridMode) D1CobaltBorder else D1Border),
                                modifier = Modifier.clickable {
                                    val next = !isGridMode
                                    isGridMode = next
                                    bindStore.fileBrowserGridMode = next
                                }
                            ) {
                                Box(
                                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 7.dp),
                                    contentAlignment = Alignment.Center
                                ) {
                                    Icon(
                                        imageVector = if (isGridMode) Icons.Rounded.ViewList else Icons.Rounded.GridView,
                                        contentDescription = if (isGridMode) "切换列表视图" else "切换网格画廊视图",
                                        tint = D1Cobalt,
                                        modifier = Modifier.size(15.dp)
                                    )
                                }
                            }
                        }
                        LazyRow(
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            items(FileTypeFilter.entries, key = { it.name }) { filter ->
                                val selected = typeFilter == filter
                                Surface(
                                    shape = RoundedCornerShape(999.dp),
                                    color = if (selected) D1Cobalt else D1Canvas,
                                    border = if (selected) null else BorderStroke(0.5.dp, D1Border),
                                    modifier = Modifier.clickable { typeFilter = filter }
                                ) {
                                    Text(
                                        text = filter.label,
                                        fontSize = 11.sp,
                                        fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                                        color = if (selected) Color.White else D1InkSecondary,
                                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp)
                                    )
                                }
                            }
                        }
                    }
                    HorizontalDivider(color = D1Border, thickness = 0.5.dp)

                    // Top Selection Bar: master Checkbox + "全选" + file/folder breakdown
                    val selectedEntries = remember(displayedEntries, selectedPaths) {
                        displayedEntries.filter { it.path in selectedPaths }
                    }
                    val selectedFileCount = remember(selectedEntries) { selectedEntries.count { !it.isDir } }
                    val selectedDirCount = remember(selectedEntries) { selectedEntries.count { it.isDir } }
                    if (displayedEntries.isNotEmpty()) {
                        val allSelected = displayedEntries.isNotEmpty() && selectedPaths.size >= displayedEntries.size &&
                            displayedEntries.all { it.path in selectedPaths }
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .background(if (selectedPaths.isNotEmpty()) D1CobaltSoft else D1Card)
                                .padding(horizontal = 8.dp, vertical = 2.dp),
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Checkbox(
                                checked = allSelected,
                                onCheckedChange = { checked ->
                                    selectedPaths = if (checked) {
                                        displayedEntries.map { it.path }.toSet()
                                    } else {
                                        emptySet()
                                    }
                                },
                                enabled = !isMutatingFs && batchProgressText == null,
                                colors = CheckboxDefaults.colors(
                                    checkedColor = D1Cobalt,
                                    uncheckedColor = D1InkMuted,
                                    checkmarkColor = Color.White
                                )
                            )
                            Text(
                                text = "全选",
                                fontSize = 12.sp,
                                fontWeight = FontWeight.Medium,
                                color = D1InkPrimary,
                                modifier = Modifier.clickable(enabled = !isMutatingFs && batchProgressText == null) {
                                    selectedPaths = if (allSelected) {
                                        emptySet()
                                    } else {
                                        displayedEntries.map { it.path }.toSet()
                                    }
                                }
                            )
                            Spacer(Modifier.width(10.dp))
                            Text(
                                text = if (selectedPaths.isNotEmpty()) {
                                    "已选 ${selectedPaths.size} 项（$selectedFileCount 文件 / $selectedDirCount 文件夹）"
                                } else {
                                    "已选 0 项"
                                },
                                fontSize = 11.sp,
                                fontWeight = if (selectedPaths.isNotEmpty()) FontWeight.SemiBold else FontWeight.Normal,
                                color = if (selectedPaths.isNotEmpty()) D1Cobalt else D1InkMuted,
                                style = TnumStyle,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f)
                            )
                            batchProgressText?.let { progress ->
                                Text(
                                    text = progress,
                                    fontSize = 11.sp,
                                    fontWeight = FontWeight.Medium,
                                    color = D1Cobalt,
                                    style = TnumStyle,
                                    modifier = Modifier.padding(end = 8.dp)
                                )
                            }
                        }
                        HorizontalDivider(color = D1Border, thickness = 0.5.dp)
                    }

                    // Batch Action Bar (visible when any item is selected)
                    AnimatedVisibility(visible = selectedPaths.isNotEmpty()) {
                        Column(
                            modifier = Modifier
                                .fillMaxWidth()
                                .background(D1CobaltSoft)
                                .padding(horizontal = 12.dp, vertical = 8.dp),
                            verticalArrangement = Arrangement.spacedBy(4.dp)
                        ) {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp)
                            ) {
                                Button(
                                    onClick = {
                                        val filesToDownload = selectedEntries.filter { !it.isDir }
                                        if (filesToDownload.isEmpty()) {
                                            onNotify("仅选择了文件夹，暂不支持批量下载文件夹", true)
                                        } else {
                                            filesToDownload.forEach { pullRemoteFile(it.path) }
                                            onNotify("已加入 ${filesToDownload.size} 个下载任务", false)
                                            selectedPaths = emptySet()
                                        }
                                    },
                                    enabled = !isMutatingFs && batchProgressText == null && selectedFileCount > 0,
                                    shape = RoundedCornerShape(9.dp),
                                    colors = ButtonDefaults.buttonColors(containerColor = D1Cobalt),
                                    contentPadding = PaddingValues(horizontal = 12.dp, vertical = 6.dp)
                                ) {
                                    Icon(Icons.Rounded.Download, contentDescription = null, modifier = Modifier.size(15.dp))
                                    Spacer(Modifier.width(4.dp))
                                    Text(
                                        text = if (selectedFileCount > 0) "批量下载 ($selectedFileCount)" else "批量下载",
                                        fontSize = 12.sp,
                                        fontWeight = FontWeight.SemiBold,
                                        style = TnumStyle
                                    )
                                }
                                Button(
                                    onClick = { showBatchDeleteConfirm = true },
                                    enabled = !isMutatingFs && batchProgressText == null,
                                    shape = RoundedCornerShape(9.dp),
                                    colors = ButtonDefaults.buttonColors(containerColor = D1Danger),
                                    contentPadding = PaddingValues(horizontal = 12.dp, vertical = 6.dp)
                                ) {
                                    Icon(Icons.Rounded.DeleteOutline, contentDescription = null, modifier = Modifier.size(15.dp))
                                    Spacer(Modifier.width(4.dp))
                                    Text("批量删除", fontSize = 12.sp, fontWeight = FontWeight.SemiBold)
                                }
                                Spacer(Modifier.weight(1f))
                                TextButton(
                                    onClick = { selectedPaths = emptySet() },
                                    enabled = !isMutatingFs && batchProgressText == null,
                                    contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp)
                                ) {
                                    Text("取消", fontSize = 12.sp, color = D1InkSecondary, fontWeight = FontWeight.Medium)
                                }
                            }
                            if (selectedFileCount == 0 && selectedDirCount > 0) {
                                Text(
                                    text = "当前仅选择了文件夹，暂不支持批量下载（可进入文件夹后下载或批量删除）",
                                    fontSize = 10.sp,
                                    color = D1Amber
                                )
                            }
                        }
                    }
                }
            }

            val filteredListEntries = remember(entries, typeFilter, searchQuery, sortField, sortAscending) {
                filterAndSortFileEntries(
                    entries = entries,
                    typeFilter = typeFilter,
                    query = searchQuery,
                    sortField = sortField,
                    ascending = sortAscending
                )
            }
            // Directory Entries List or Gallery Grid (keyed LazyListState preserves exact scroll position in list mode)
            PullToRefreshBox(
                isRefreshing = isLoadingDir || isSilentRefreshing,
                onRefresh = { openFolder(activeBrowsePath, pushHistory = false) },
                modifier = Modifier.fillMaxSize()
            ) {
                if (isGridMode) {
                    LazyVerticalGrid(
                        columns = GridCells.Adaptive(minSize = 110.dp),
                        modifier = Modifier.fillMaxSize(),
                        contentPadding = PaddingValues(horizontal = 12.dp, vertical = 12.dp),
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                        verticalArrangement = Arrangement.spacedBy(10.dp)
                    ) {
                        if (browserError != null) {
                            item(key = "__grid_error__", span = { GridItemSpan(maxLineSpan) }) {
                                D1SurfaceCard {
                                    Row(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .padding(14.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(10.dp)
                                    ) {
                                        Icon(Icons.Rounded.WarningAmber, contentDescription = null, tint = D1Danger, modifier = Modifier.size(20.dp))
                                        Text(
                                            text = browserError ?: "读取目录失败",
                                            fontSize = 12.sp,
                                            color = D1Danger,
                                            modifier = Modifier.weight(1f)
                                        )
                                        TextButton(onClick = { openFolder(activeBrowsePath, pushHistory = false) }) {
                                            Text("重试", fontSize = 12.sp, color = D1Cobalt)
                                        }
                                    }
                                }
                            }
                        } else if (!isLoadingDir && filteredListEntries.isEmpty()) {
                            item(key = "__grid_empty__", span = { GridItemSpan(maxLineSpan) }) {
                                D1SurfaceCard {
                                    Column(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .padding(24.dp),
                                        horizontalAlignment = Alignment.CenterHorizontally,
                                        verticalArrangement = Arrangement.spacedBy(10.dp)
                                    ) {
                                        Icon(
                                            imageVector = Icons.Rounded.FolderOpen,
                                            contentDescription = null,
                                            tint = D1InkMuted,
                                            modifier = Modifier.size(36.dp)
                                        )
                                        Text(
                                            text = if (entries.isEmpty()) "此文件夹为空" else "无匹配文件",
                                            fontSize = 14.sp,
                                            fontWeight = FontWeight.Medium,
                                            color = D1InkSecondary
                                        )
                                        Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                                            if (entries.isNotEmpty()) {
                                                OutlinedButton(
                                                    onClick = {
                                                        typeFilter = FileTypeFilter.ALL
                                                        searchQuery = ""
                                                    },
                                                    shape = RoundedCornerShape(10.dp),
                                                    border = BorderStroke(1.dp, D1Border)
                                                ) {
                                                    Text("清除筛选", fontSize = 12.sp, color = D1Cobalt)
                                                }
                                            } else {
                                                OutlinedButton(
                                                    onClick = { filePicker.launch(arrayOf("*/*")) },
                                                    shape = RoundedCornerShape(10.dp),
                                                    border = BorderStroke(1.dp, D1Border)
                                                ) {
                                                    Text("上传文件", fontSize = 12.sp, color = D1Cobalt)
                                                }
                                                OutlinedButton(
                                                    onClick = { showMkdirDialog = true },
                                                    shape = RoundedCornerShape(10.dp),
                                                    border = BorderStroke(1.dp, D1Border)
                                                ) {
                                                    Text("新建文件夹", fontSize = 12.sp, color = D1InkPrimary)
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        } else {
                            gridItems(
                                items = filteredListEntries,
                                key = { entry -> entry.path }
                            ) { entry ->
                                val isSelected = entry.path in selectedPaths
                                val previewKind = if (entry.isDir) "none" else classifyAndroidPreviewKind(entry.name)
                                val badge = fileBadgeStyle(entry.isDir, previewKind)
                                val (thumbUrl, fallbackThumbUrl) = remember(
                                    activeChannel,
                                    status.localApiUrl,
                                    controllerUrl,
                                    masterToken,
                                    activeHostKey,
                                    entry.path,
                                    entry.size,
                                    entry.modifiedUnix,
                                    entry.isDir,
                                    networkConfig.allowFileProxy
                                ) {
                                    resolveThumbnailUrls(
                                        activeChannel = activeChannel,
                                        status = status,
                                        controllerUrl = controllerUrl,
                                        masterToken = masterToken,
                                        hostId = activeHostKey,
                                        entry = entry,
                                        allowFileProxy = networkConfig.allowFileProxy,
                                        maxDim = 320
                                    )
                                }
                                val isProxyThumbChannel = activeChannel == "proxy" ||
                                    (activeChannel == "direct" && status.localApiUrl.isNullOrBlank() && thumbUrl != null)

                                Surface(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .clip(RoundedCornerShape(14.dp))
                                        .combinedClickable(
                                            enabled = !isLoadingDir && !isMutatingFs,
                                            onClick = {
                                                if (selectedPaths.isNotEmpty()) {
                                                    selectedPaths = if (isSelected) {
                                                        selectedPaths - entry.path
                                                    } else {
                                                        selectedPaths + entry.path
                                                    }
                                                } else {
                                                    when {
                                                        entry.isDir -> openFolder(entry.path)
                                                        previewKind != "none" -> previewEntry = entry
                                                        else -> pullRemoteFile(entry.path)
                                                    }
                                                }
                                            },
                                            onLongClick = {
                                                if (!isMutatingFs && batchProgressText == null) {
                                                    selectedPaths = if (isSelected) {
                                                        selectedPaths - entry.path
                                                    } else {
                                                        selectedPaths + entry.path
                                                    }
                                                }
                                            }
                                        ),
                                    shape = RoundedCornerShape(14.dp),
                                    color = if (isSelected) D1CobaltSoft else D1Card,
                                    border = BorderStroke(
                                        width = if (isSelected) 1.5.dp else 0.5.dp,
                                        color = if (isSelected) D1Cobalt else D1Border
                                    )
                                ) {
                                    Column(modifier = Modifier.fillMaxWidth()) {
                                        Box(modifier = Modifier.fillMaxWidth()) {
                                            FileThumbnailBadge(
                                                hostId = activeHostKey,
                                                entry = entry,
                                                previewKind = previewKind,
                                                badgeBg = badge.bg,
                                                badgeIcon = badge.icon,
                                                badgeTint = badge.fg,
                                                thumbUrl = thumbUrl,
                                                fallbackThumbUrl = fallbackThumbUrl,
                                                authToken = masterToken,
                                                isProxyChannel = isProxyThumbChannel,
                                                isPaused = previewEntry != null,
                                                modifier = Modifier
                                                    .fillMaxWidth()
                                                    .aspectRatio(1f),
                                                cornerRadius = 12.dp,
                                                placeholderIconSize = 34.dp,
                                                videoPlayBadgeSize = 26.dp
                                            )
                                            if (selectedPaths.isNotEmpty() || isSelected) {
                                                Surface(
                                                    shape = CircleShape,
                                                    color = if (isSelected) D1Cobalt else Color(0x88000000),
                                                    border = BorderStroke(1.dp, Color.White),
                                                    modifier = Modifier
                                                        .align(Alignment.TopEnd)
                                                        .padding(6.dp)
                                                        .size(22.dp)
                                                ) {
                                                    Box(contentAlignment = Alignment.Center) {
                                                        if (isSelected) {
                                                            Icon(
                                                                imageVector = Icons.Rounded.CheckCircle,
                                                                contentDescription = "已选",
                                                                tint = Color.White,
                                                                modifier = Modifier.size(16.dp)
                                                            )
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                        Column(
                                            modifier = Modifier
                                                .fillMaxWidth()
                                                .padding(horizontal = 8.dp, vertical = 7.dp),
                                            verticalArrangement = Arrangement.spacedBy(2.dp)
                                        ) {
                                            Text(
                                                text = entry.name,
                                                fontSize = 11.sp,
                                                lineHeight = 14.sp,
                                                fontWeight = if (entry.isDir || isSelected) FontWeight.SemiBold else FontWeight.Medium,
                                                color = D1InkPrimary,
                                                maxLines = 2,
                                                minLines = 2,
                                                overflow = TextOverflow.Ellipsis
                                            )
                                            Text(
                                                text = if (entry.isDir) "文件夹" else formatBytes(entry.size),
                                                fontSize = 10.sp,
                                                color = D1InkMuted,
                                                style = TnumStyle,
                                                maxLines = 1,
                                                overflow = TextOverflow.Ellipsis
                                            )
                                        }
                                    }
                                }
                            }
                        }
                    }
                } else {
                LazyColumn(
                    state = browserListState,
                    modifier = Modifier.fillMaxSize(),
                    contentPadding = PaddingValues(horizontal = 16.dp, vertical = 12.dp)
                ) {
                if (browserError != null) {
                    item(key = "__error__") {
                        D1SurfaceCard {
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(14.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(10.dp)
                            ) {
                                Icon(Icons.Rounded.WarningAmber, contentDescription = null, tint = D1Danger, modifier = Modifier.size(20.dp))
                                Text(
                                    text = browserError ?: "读取目录失败",
                                    fontSize = 12.sp,
                                    color = D1Danger,
                                    modifier = Modifier.weight(1f)
                                )
                                TextButton(onClick = { openFolder(activeBrowsePath, pushHistory = false) }) {
                                    Text("重试", fontSize = 12.sp, color = D1Cobalt)
                                }
                            }
                        }
                    }
                } else if (!isLoadingDir && filteredListEntries.isEmpty()) {
                    item(key = "__empty__") {
                        D1SurfaceCard {
                            Column(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(24.dp),
                                horizontalAlignment = Alignment.CenterHorizontally,
                                verticalArrangement = Arrangement.spacedBy(10.dp)
                            ) {
                                Icon(
                                    imageVector = Icons.Rounded.FolderOpen,
                                    contentDescription = null,
                                    tint = D1InkMuted,
                                    modifier = Modifier.size(36.dp)
                                )
                                Text(
                                    text = if (entries.isEmpty()) "此文件夹为空" else "无匹配文件",
                                    fontSize = 14.sp,
                                    fontWeight = FontWeight.Medium,
                                    color = D1InkSecondary
                                )
                                Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                                    if (entries.isNotEmpty()) {
                                        OutlinedButton(
                                            onClick = {
                                                typeFilter = FileTypeFilter.ALL
                                                searchQuery = ""
                                            },
                                            shape = RoundedCornerShape(10.dp),
                                            border = BorderStroke(1.dp, D1Border)
                                        ) {
                                            Text("清除筛选", fontSize = 12.sp, color = D1Cobalt)
                                        }
                                    } else {
                                        OutlinedButton(
                                            onClick = { filePicker.launch(arrayOf("*/*")) },
                                            shape = RoundedCornerShape(10.dp),
                                            border = BorderStroke(1.dp, D1Border)
                                        ) {
                                            Text("上传文件", fontSize = 12.sp, color = D1Cobalt)
                                        }
                                        OutlinedButton(
                                            onClick = { showMkdirDialog = true },
                                            shape = RoundedCornerShape(10.dp),
                                            border = BorderStroke(1.dp, D1Border)
                                        ) {
                                            Text("新建文件夹", fontSize = 12.sp, color = D1InkPrimary)
                                        }
                                    }
                                }
                            }
                        }
                    }
                } else {
                    itemsIndexed(
                        items = filteredListEntries,
                        key = { _, entry -> entry.path }
                    ) { idx, entry ->
                        val isFirst = idx == 0
                        val isLast = idx == filteredListEntries.lastIndex
                        val isSelected = entry.path in selectedPaths
                        val previewKind = if (entry.isDir) "none" else classifyAndroidPreviewKind(entry.name)
                        val badge = fileBadgeStyle(entry.isDir, previewKind)
                        val rowShape = when {
                            isFirst && isLast -> RoundedCornerShape(16.dp)
                            isFirst -> RoundedCornerShape(topStart = 16.dp, topEnd = 16.dp)
                            isLast -> RoundedCornerShape(bottomStart = 16.dp, bottomEnd = 16.dp)
                            else -> RoundedCornerShape(0.dp)
                        }

                        Surface(
                            modifier = Modifier.fillMaxWidth(),
                            shape = rowShape,
                            color = if (isSelected) D1CobaltSoft else D1Card,
                            border = BorderStroke(0.5.dp, if (isSelected) D1CobaltBorder else D1Border)
                        ) {
                            Column {
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .clickable(enabled = !isLoadingDir && !isMutatingFs) {
                                            if (selectedPaths.isNotEmpty()) {
                                                // Refined selection UX: tapping any row in selection mode toggles selection
                                                selectedPaths = if (isSelected) {
                                                    selectedPaths - entry.path
                                                } else {
                                                    selectedPaths + entry.path
                                                }
                                            } else {
                                                when {
                                                    entry.isDir -> openFolder(entry.path)
                                                    previewKind != "none" -> previewEntry = entry
                                                    else -> pullRemoteFile(entry.path)
                                                }
                                            }
                                        }
                                        .padding(start = 4.dp, end = 8.dp, top = 8.dp, bottom = 8.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(6.dp)
                                ) {
                                    Checkbox(
                                        checked = isSelected,
                                        onCheckedChange = { checked ->
                                            selectedPaths = if (checked) {
                                                selectedPaths + entry.path
                                            } else {
                                                selectedPaths - entry.path
                                            }
                                        },
                                        enabled = !isMutatingFs && batchProgressText == null,
                                        colors = CheckboxDefaults.colors(
                                            checkedColor = D1Cobalt,
                                            uncheckedColor = D1InkMuted,
                                            checkmarkColor = Color.White
                                        ),
                                        modifier = Modifier.size(36.dp)
                                    )
                                    val (thumbUrl, fallbackThumbUrl) = remember(
                                        activeChannel,
                                        status.localApiUrl,
                                        controllerUrl,
                                        masterToken,
                                        activeHostKey,
                                        entry.path,
                                        entry.size,
                                        entry.modifiedUnix,
                                        entry.isDir,
                                        networkConfig.allowFileProxy
                                    ) {
                                        resolveThumbnailUrls(
                                            activeChannel = activeChannel,
                                            status = status,
                                            controllerUrl = controllerUrl,
                                            masterToken = masterToken,
                                            hostId = activeHostKey,
                                            entry = entry,
                                            allowFileProxy = networkConfig.allowFileProxy,
                                            maxDim = 160
                                        )
                                    }
                                    val isProxyThumbChannel = activeChannel == "proxy" ||
                                        (activeChannel == "direct" && status.localApiUrl.isNullOrBlank() && thumbUrl != null)
                                    FileThumbnailBadge(
                                        hostId = activeHostKey,
                                        entry = entry,
                                        previewKind = previewKind,
                                        badgeBg = badge.bg,
                                        badgeIcon = badge.icon,
                                        badgeTint = badge.fg,
                                        thumbUrl = thumbUrl,
                                        fallbackThumbUrl = fallbackThumbUrl,
                                        authToken = masterToken,
                                        isProxyChannel = isProxyThumbChannel,
                                        isPaused = previewEntry != null
                                    )
                                    Column(
                                        modifier = Modifier
                                            .weight(1f)
                                            .padding(start = 4.dp)
                                    ) {
                                        Text(
                                            text = entry.name,
                                            fontSize = 13.sp,
                                            fontWeight = if (entry.isDir || isSelected) FontWeight.Medium else FontWeight.Normal,
                                            color = D1InkPrimary,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis
                                        )
                                        Row(
                                            verticalAlignment = Alignment.CenterVertically,
                                            horizontalArrangement = Arrangement.spacedBy(6.dp)
                                        ) {
                                            Text(
                                                text = if (entry.isDir) "文件夹" else formatBytes(entry.size),
                                                fontSize = 11.sp,
                                                color = D1InkMuted,
                                                style = TnumStyle
                                            )
                                            if (previewKind != "none") {
                                                Surface(
                                                    shape = RoundedCornerShape(4.dp),
                                                    color = badge.bg
                                                ) {
                                                    Text(
                                                        text = when (previewKind) {
                                                            "video" -> "视频"
                                                            "audio" -> "音频"
                                                            "image" -> "图片"
                                                            "pdf" -> "PDF"
                                                            "docx" -> "Word"
                                                            "xlsx" -> "表格"
                                                            else -> "文本"
                                                        },
                                                        fontSize = 9.sp,
                                                        fontWeight = FontWeight.SemiBold,
                                                        color = badge.fg,
                                                        modifier = Modifier.padding(horizontal = 4.dp, vertical = 1.dp)
                                                    )
                                                }
                                            }
                                        }
                                    }
                                    if (!entry.isDir) {
                                        IconButton(
                                            onClick = { pullRemoteFile(entry.path) },
                                            enabled = !isMutatingFs,
                                            modifier = Modifier.size(40.dp)
                                        ) {
                                            Icon(
                                                imageVector = Icons.Rounded.Download,
                                                contentDescription = "下载",
                                                tint = D1Cobalt,
                                                modifier = Modifier.size(20.dp)
                                            )
                                        }
                                    }
                                    var rowMenuExpanded by remember(entry.path) { mutableStateOf(false) }
                                    Box {
                                        IconButton(
                                            onClick = { rowMenuExpanded = true },
                                            enabled = !isMutatingFs,
                                            modifier = Modifier.size(40.dp)
                                        ) {
                                            Icon(
                                                imageVector = Icons.Rounded.MoreVert,
                                                contentDescription = "更多操作",
                                                tint = D1InkSecondary,
                                                modifier = Modifier.size(20.dp)
                                            )
                                        }
                                        DropdownMenu(
                                            expanded = rowMenuExpanded,
                                            onDismissRequest = { rowMenuExpanded = false },
                                            containerColor = D1Card
                                        ) {
                                            if (!entry.isDir && previewKind != "none") {
                                                DropdownMenuItem(
                                                    text = { Text("预览", fontSize = 13.sp, color = D1InkPrimary) },
                                                    leadingIcon = {
                                                        Icon(
                                                            imageVector = if (previewKind == "video" || previewKind == "audio") {
                                                                Icons.Rounded.PlayArrow
                                                            } else {
                                                                Icons.Rounded.Visibility
                                                            },
                                                            contentDescription = null,
                                                            tint = badge.fg,
                                                            modifier = Modifier.size(18.dp)
                                                        )
                                                    },
                                                    onClick = {
                                                        rowMenuExpanded = false
                                                        previewEntry = entry
                                                    }
                                                )
                                            }
                                            if (!entry.isDir) {
                                                DropdownMenuItem(
                                                    text = { Text("下载", fontSize = 13.sp, color = D1InkPrimary) },
                                                    leadingIcon = {
                                                        Icon(
                                                            imageVector = Icons.Rounded.Download,
                                                            contentDescription = null,
                                                            tint = D1Cobalt,
                                                            modifier = Modifier.size(18.dp)
                                                        )
                                                    },
                                                    onClick = {
                                                        rowMenuExpanded = false
                                                        pullRemoteFile(entry.path)
                                                    }
                                                )
                                            }
                                            DropdownMenuItem(
                                                text = { Text("重命名", fontSize = 13.sp, color = D1InkPrimary) },
                                                leadingIcon = {
                                                    Icon(
                                                        imageVector = Icons.Rounded.Edit,
                                                        contentDescription = null,
                                                        tint = D1InkSecondary,
                                                        modifier = Modifier.size(18.dp)
                                                    )
                                                },
                                                onClick = {
                                                    rowMenuExpanded = false
                                                    pendingRenameEntry = entry
                                                }
                                            )
                                            HorizontalDivider(color = D1Border, thickness = 0.5.dp)
                                            DropdownMenuItem(
                                                text = { Text("删除", fontSize = 13.sp, color = D1Danger) },
                                                leadingIcon = {
                                                    Icon(
                                                        imageVector = Icons.Rounded.DeleteOutline,
                                                        contentDescription = null,
                                                        tint = D1Danger,
                                                        modifier = Modifier.size(18.dp)
                                                    )
                                                },
                                                onClick = {
                                                    rowMenuExpanded = false
                                                    pendingDeleteEntry = entry
                                                }
                                            )
                                        }
                                    }
                                }
                                if (!isLast) {
                                    HorizontalDivider(color = D1Border, thickness = 0.5.dp)
                                }
                            }
                        }
                    }
                }
                }
                }
            }
        }
    }

    pendingUploadConflict?.let { batch ->
        val existingSet = remember(entries) { entries.map { it.name }.toSet() }
        val existingLower = remember(existingSet) { existingSet.map { it.trim().lowercase(Locale.US) }.toSet() }
        val collidingNames = remember(batch, existingLower) {
            batch.map { it.second }.filter { it.lowercase(Locale.US) in existingLower }
        }
        val conflictSummary = when {
            collidingNames.size <= 1 -> "「${collidingNames.firstOrNull().orEmpty()}」已存在于当前目录。"
            else -> "共 ${collidingNames.size} 个文件与当前目录重名（如「${collidingNames.first()}」等）。"
        }
        AlertDialog(
            onDismissRequest = { pendingUploadConflict = null },
            containerColor = D1Card,
            title = { Text("发现同名文件", fontWeight = FontWeight.Bold, color = D1InkPrimary) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Text(
                        text = "$conflictSummary 请选择处理方式：",
                        fontSize = 13.sp,
                        color = D1InkSecondary,
                        lineHeight = 18.sp
                    )
                    Button(
                        onClick = {
                            pendingUploadConflict = null
                            batch.forEach { (uri, name) -> enqueueUploadUri(uri, name) }
                        },
                        modifier = Modifier.fillMaxWidth(),
                        shape = RoundedCornerShape(10.dp),
                        colors = ButtonDefaults.buttonColors(containerColor = D1Danger)
                    ) {
                        Text("覆盖原文件", fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
                    }
                    OutlinedButton(
                        onClick = {
                            pendingUploadConflict = null
                            val runningNames = existingSet.toMutableSet()
                            batch.forEach { (uri, name) ->
                                val unique = resolveUniqueFileName(runningNames, name)
                                runningNames.add(unique)
                                enqueueUploadUri(uri, unique)
                            }
                        },
                        modifier = Modifier.fillMaxWidth(),
                        shape = RoundedCornerShape(10.dp),
                        border = BorderStroke(1.dp, D1Cobalt)
                    ) {
                        Text("保留两者（自动编号）", fontSize = 13.sp, color = D1Cobalt, fontWeight = FontWeight.SemiBold)
                    }
                }
            },
            confirmButton = {},
            dismissButton = {
                TextButton(onClick = { pendingUploadConflict = null }) {
                    Text("取消", color = D1InkSecondary)
                }
            }
        )
    }

    renamingShortcutTarget?.let { (targetEntry, isCustomTarget) ->
        var labelInput by remember(targetEntry.path, isCustomTarget) {
            mutableStateOf(targetEntry.label)
        }
        AlertDialog(
            onDismissRequest = { renamingShortcutTarget = null },
            containerColor = D1Card,
            title = { Text("重命名快捷目录", fontWeight = FontWeight.Bold) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = targetEntry.path,
                        fontSize = 11.sp,
                        color = D1InkMuted,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis
                    )
                    OutlinedTextField(
                        value = labelInput,
                        onValueChange = { labelInput = it },
                        label = { Text("显示名称") },
                        placeholder = { Text(if (isCustomTarget) "输入新名称" else "留空恢复默认名称") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth()
                    )
                }
            },
            confirmButton = {
                Button(
                    onClick = {
                        val trimmed = labelInput.trim()
                        if (isCustomTarget) {
                            if (trimmed.isNotEmpty() && activeHostKey.isNotBlank()) {
                                customShortcuts = bindStore.renameCustomShortcut(
                                    activeHostKey,
                                    targetEntry.path,
                                    trimmed
                                )
                                onNotify("已重命名为「$trimmed」", false)
                            }
                        } else if (activeHostKey.isNotBlank()) {
                            val normKey = normalizeShortcutPathKey(targetEntry.path)
                            if (normKey.isNotEmpty()) {
                                val nextLabels = shortcutPrefs.labelOverrides.toMutableMap()
                                if (trimmed.isEmpty()) {
                                    nextLabels.remove(normKey)
                                } else {
                                    nextLabels[normKey] = trimmed
                                }
                                val nextPrefs = shortcutPrefs.copy(labelOverrides = nextLabels)
                                shortcutPrefs = nextPrefs
                                bindStore.saveShortcutPrefs(activeHostKey, nextPrefs)
                                onNotify(
                                    if (trimmed.isEmpty()) "已恢复默认名称" else "已重命名为「$trimmed」",
                                    false
                                )
                            }
                        }
                        renamingShortcutTarget = null
                    },
                    enabled = !isCustomTarget || labelInput.trim().isNotEmpty(),
                    colors = ButtonDefaults.buttonColors(containerColor = D1Cobalt)
                ) {
                    Text("保存")
                }
            },
            dismissButton = {
                TextButton(onClick = { renamingShortcutTarget = null }) {
                    Text("取消", color = D1InkSecondary)
                }
            }
        )
    }

    if (showAddCustomShortcutDialog) {
        var pathInput by remember { mutableStateOf("") }
        var nameInput by remember { mutableStateOf("") }
        AlertDialog(
            onDismissRequest = { showAddCustomShortcutDialog = false },
            containerColor = D1Card,
            title = { Text("添加自定义快捷目录", fontWeight = FontWeight.Bold) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    OutlinedTextField(
                        value = pathInput,
                        onValueChange = { pathInput = it },
                        label = { Text("远端目录路径") },
                        placeholder = { Text(if (isWindowsHost) "D:\\Games" else "/mnt/data") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth()
                    )
                    OutlinedTextField(
                        value = nameInput,
                        onValueChange = { nameInput = it },
                        label = { Text("显示名称（可选）") },
                        placeholder = { Text("留空自动使用目录名") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth()
                    )
                }
            },
            confirmButton = {
                Button(
                    onClick = {
                        val cleanPath = pathInput.trim()
                        if (cleanPath.isNotEmpty() && activeHostKey.isNotBlank()) {
                            customShortcuts = bindStore.addCustomShortcut(
                                activeHostKey,
                                cleanPath,
                                nameInput.trim()
                            )
                            val shown = nameInput.trim().ifBlank { cleanPath }
                            onNotify("已添加快捷目录「$shown」", false)
                            showAddCustomShortcutDialog = false
                        }
                    },
                    enabled = pathInput.trim().isNotEmpty(),
                    colors = ButtonDefaults.buttonColors(containerColor = D1Cobalt)
                ) {
                    Text("添加")
                }
            },
            dismissButton = {
                TextButton(onClick = { showAddCustomShortcutDialog = false }) {
                    Text("取消", color = D1InkSecondary)
                }
            }
        )
    }

    if (showPullDialog) {
        var remoteInput by remember(defaultUploadBasePath) { mutableStateOf(defaultUploadBasePath) }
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
                        val targetDir = browsingPath ?: defaultUploadBasePath
                        if (name.isNotBlank() && hostId.isNotBlank()) {
                            val sep = if (isPathWindows(targetDir, isWindowsHost)) "\\" else "/"
                            val fullPath = targetDir.trimEnd('/', '\\') + sep + name
                            scope.launch {
                                isMutatingFs = true
                                try {
                                    if (activeChannel == "proxy") {
                                        ControllerClient.proxyFsMkdir(controllerUrl, masterToken, hostId, fullPath)
                                            .onSuccess {
                                                onNotify("已创建文件夹 $name", false)
                                                if (browsingPath == targetDir) reloadCurrentFolderSilent(targetDir)
                                            }
                                            .onFailure { err ->
                                                onNotify("创建失败: ${err.message}", true)
                                            }
                                    } else if (activeChannel == "direct" && P2pForegroundService.isEngineActive()) {
                                        val code = withContext(Dispatchers.IO) {
                                            P2pForegroundService.withActiveHandle { h ->
                                                P2pNative.nativeFsMkdirPeer(h, hostId, fullPath)
                                            } ?: P2pNative.ERR_NOT_STARTED
                                        }
                                        if (code == P2pNative.ERR_OK) {
                                            onNotify("已创建文件夹 $name", false)
                                            if (browsingPath == targetDir) reloadCurrentFolderSilent(targetDir)
                                        } else {
                                            onNotify("创建失败 (code=$code)", true)
                                        }
                                    } else {
                                        onNotify("当前通道不可用，无法创建文件夹", true)
                                    }
                                } finally {
                                    isMutatingFs = false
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

    pendingRenameEntry?.let { entry ->
        var newNameInput by remember(entry.path) { mutableStateOf(entry.name) }
        val trimmedNewName = newNameInput.trim()
        val hasInvalidSlash = trimmedNewName.contains('/') || trimmedNewName.contains('\\')
        val canSubmitRename = trimmedNewName.isNotEmpty() && trimmedNewName != entry.name && !hasInvalidSlash
        AlertDialog(
            onDismissRequest = { pendingRenameEntry = null },
            containerColor = D1Card,
            title = {
                Text(
                    text = if (entry.isDir) "重命名文件夹" else "重命名文件",
                    fontWeight = FontWeight.Bold
                )
            },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = entry.path,
                        fontSize = 11.sp,
                        color = D1InkMuted,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis
                    )
                    OutlinedTextField(
                        value = newNameInput,
                        onValueChange = { newNameInput = it },
                        label = { Text("新名称") },
                        singleLine = true,
                        isError = hasInvalidSlash,
                        supportingText = if (hasInvalidSlash) {
                            { Text("名称不能包含 / 或 \\", fontSize = 11.sp, color = D1Danger) }
                        } else null,
                        modifier = Modifier.fillMaxWidth()
                    )
                }
            },
            confirmButton = {
                Button(
                    onClick = {
                        val finalName = trimmedNewName
                        pendingRenameEntry = null
                        val hostId = activeHost?.deviceId.orEmpty()
                        val targetDir = browsingPath
                        if (hostId.isNotBlank() && finalName.isNotEmpty()) {
                            val pathIsWin = isPathWindows(entry.path, isWindowsHost)
                            val parent = parentPath(entry.path, pathIsWin)
                            val sep = if (pathIsWin) "\\" else "/"
                            val destPath = parent.trimEnd('/', '\\') + sep + finalName
                            scope.launch {
                                isMutatingFs = true
                                try {
                                    if (activeChannel == "proxy") {
                                        ControllerClient.proxyFsRename(
                                            controllerUrl = controllerUrl,
                                            token = masterToken,
                                            deviceId = hostId,
                                            from = entry.path,
                                            to = destPath
                                        ).onSuccess {
                                            onNotify("已重命名为「$finalName」", false)
                                            if (targetDir != null && browsingPath == targetDir) {
                                                reloadCurrentFolderSilent(targetDir)
                                            }
                                        }.onFailure { err ->
                                            onNotify("重命名失败：${UserFacingMessages.transferErrorToChinese(err.message, null)}", true)
                                        }
                                    } else if (activeChannel == "direct" && P2pForegroundService.isEngineActive()) {
                                        val code = withContext(Dispatchers.IO) {
                                            P2pForegroundService.withActiveHandle { h ->
                                                P2pNative.nativeFsRenamePeer(h, hostId, entry.path, destPath)
                                            } ?: P2pNative.ERR_NOT_STARTED
                                        }
                                        if (code == P2pNative.ERR_OK) {
                                            onNotify("已重命名为「$finalName」", false)
                                            if (targetDir != null && browsingPath == targetDir) {
                                                reloadCurrentFolderSilent(targetDir)
                                            }
                                        } else {
                                            onNotify("重命名失败：${UserFacingMessages.transferErrorToChinese(null, code)}", true)
                                        }
                                    } else {
                                        onNotify("当前通道不可用，无法重命名", true)
                                    }
                                } finally {
                                    isMutatingFs = false
                                }
                            }
                        }
                    },
                    enabled = canSubmitRename,
                    colors = ButtonDefaults.buttonColors(containerColor = D1Cobalt)
                ) {
                    Text("确定")
                }
            },
            dismissButton = {
                TextButton(onClick = { pendingRenameEntry = null }) {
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
                        val targetDir = browsingPath
                        if (hostId.isNotBlank()) {
                            // Optimistically remove immediately to preserve exact scroll position without blankout
                            val previousEntries = entries
                            entries = entries.filterNot { it.path == entry.path }
                            selectedPaths = selectedPaths - entry.path
                            val chLabel = if (activeChannel == "proxy") "应急代理" else "直连"
                            browserMessage = "共 ${entries.size} 项（$chLabel）"
                            scope.launch {
                                isMutatingFs = true
                                try {
                                    if (activeChannel == "proxy") {
                                        ControllerClient.proxyFsDelete(
                                            controllerUrl = controllerUrl,
                                            token = masterToken,
                                            deviceId = hostId,
                                            path = entry.path,
                                            recursive = entry.isDir
                                        ).onSuccess {
                                            onNotify("已删除 ${entry.name}", false)
                                            if (targetDir != null && browsingPath == targetDir) {
                                                reloadCurrentFolderSilent(targetDir)
                                            }
                                        }.onFailure { err ->
                                            if (browsingPath == targetDir) {
                                                entries = previousEntries
                                                browserMessage = "共 ${previousEntries.size} 项（$chLabel）"
                                                if (targetDir != null) reloadCurrentFolderSilent(targetDir)
                                            }
                                            onNotify("删除失败: ${err.message}", true)
                                        }
                                    } else if (activeChannel == "direct" && P2pForegroundService.isEngineActive()) {
                                        val code = withContext(Dispatchers.IO) {
                                            P2pForegroundService.withActiveHandle { h ->
                                                P2pNative.nativeFsDeletePeer(h, hostId, entry.path, entry.isDir)
                                            } ?: P2pNative.ERR_NOT_STARTED
                                        }
                                        if (code == P2pNative.ERR_OK) {
                                            onNotify("已删除 ${entry.name}", false)
                                            if (targetDir != null && browsingPath == targetDir) {
                                                reloadCurrentFolderSilent(targetDir)
                                            }
                                        } else {
                                            if (browsingPath == targetDir) {
                                                entries = previousEntries
                                                browserMessage = "共 ${previousEntries.size} 项（$chLabel）"
                                                if (targetDir != null) reloadCurrentFolderSilent(targetDir)
                                            }
                                            onNotify("删除失败：${UserFacingMessages.transferErrorToChinese(null, code)}", true)
                                        }
                                    } else {
                                        if (browsingPath == targetDir) {
                                            entries = previousEntries
                                            browserMessage = "共 ${previousEntries.size} 项（$chLabel）"
                                        }
                                        onNotify("当前通道不可用，无法删除", true)
                                    }
                                } finally {
                                    isMutatingFs = false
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

    if (showBatchDeleteConfirm) {
        val targets = entries.filter { it.path in selectedPaths }
        val dirCount = targets.count { it.isDir }
        AlertDialog(
            onDismissRequest = { showBatchDeleteConfirm = false },
            containerColor = D1Card,
            title = { Text("确认批量删除", fontWeight = FontWeight.Bold) },
            text = {
                Text(
                    text = if (dirCount > 0) {
                        "确定删除已选的 ${targets.size} 项（含 $dirCount 个文件夹，将递归删除）吗？此操作不可撤销。"
                    } else {
                        "确定删除已选的 ${targets.size} 个文件吗？此操作不可撤销。"
                    },
                    fontSize = 13.sp,
                    color = D1InkSecondary
                )
            },
            confirmButton = {
                Button(
                    onClick = {
                        showBatchDeleteConfirm = false
                        val hostId = activeHost?.deviceId.orEmpty()
                        val targetDir = browsingPath
                        if (hostId.isNotBlank() && targets.isNotEmpty()) {
                            val chLabel = if (activeChannel == "proxy") "应急代理" else "直连"
                            scope.launch {
                                isMutatingFs = true
                                var okCount = 0
                                var failCount = 0
                                try {
                                    targets.forEachIndexed { idx, item ->
                                        batchProgressText = "正在删除 ${idx + 1}/${targets.size}…"
                                        val deleted = when {
                                            activeChannel == "proxy" -> {
                                                ControllerClient.proxyFsDelete(
                                                    controllerUrl = controllerUrl,
                                                    token = masterToken,
                                                    deviceId = hostId,
                                                    path = item.path,
                                                    recursive = item.isDir
                                                ).isSuccess
                                            }
                                            activeChannel == "direct" && P2pForegroundService.isEngineActive() -> {
                                                val code = withContext(Dispatchers.IO) {
                                                    P2pForegroundService.withActiveHandle { h ->
                                                        P2pNative.nativeFsDeletePeer(h, hostId, item.path, item.isDir)
                                                    } ?: P2pNative.ERR_NOT_STARTED
                                                }
                                                code == P2pNative.ERR_OK
                                            }
                                            else -> false
                                        }
                                        if (deleted) {
                                            okCount += 1
                                            if (browsingPath == targetDir) {
                                                entries = entries.filterNot { it.path == item.path }
                                                selectedPaths = selectedPaths - item.path
                                                browserMessage = "共 ${entries.size} 项（$chLabel）"
                                            }
                                        } else {
                                            failCount += 1
                                        }
                                    }
                                    if (failCount == 0) {
                                        onNotify("已删除 $okCount 项", false)
                                    } else {
                                        onNotify("已删除 $okCount 项，失败 $failCount 项", true)
                                    }
                                    if (targetDir != null && browsingPath == targetDir) {
                                        reloadCurrentFolderSilent(targetDir)
                                    }
                                } finally {
                                    batchProgressText = null
                                    isMutatingFs = false
                                }
                            }
                        }
                    },
                    colors = ButtonDefaults.buttonColors(containerColor = D1Danger)
                ) {
                    Text("确认删除 (${targets.size})")
                }
            },
            dismissButton = {
                TextButton(onClick = { showBatchDeleteConfirm = false }) {
                    Text("取消", color = D1InkSecondary)
                }
            }
        )
    }

    previewEntry?.let { entry ->
        val hostId = activeHost?.deviceId.orEmpty()
        val previewKind = classifyAndroidPreviewKind(entry.name)
        val sortedSiblings = remember(entries, typeFilter, searchQuery, sortField, sortAscending) {
            filterAndSortFileEntries(
                entries = entries,
                typeFilter = typeFilter,
                query = searchQuery,
                sortField = sortField,
                ascending = sortAscending
            )
        }
        val streamUrl = remember(
            hostId,
            entry.path,
            activeChannel,
            status.localApiUrl,
            controllerUrl,
            masterToken,
            networkConfig.allowFileProxy
        ) {
            resolveMediaStreamUrl(
                activeChannel = activeChannel,
                status = status,
                controllerUrl = controllerUrl,
                masterToken = masterToken,
                hostId = hostId,
                remotePath = entry.path,
                allowFileProxy = networkConfig.allowFileProxy
            )
        }
        val fallbackStreamUrl = remember(
            hostId,
            entry.path,
            streamUrl,
            controllerUrl,
            masterToken,
            networkConfig.allowFileProxy
        ) {
            resolveFallbackStreamUrl(
                primaryStreamUrl = streamUrl,
                controllerUrl = controllerUrl,
                masterToken = masterToken,
                hostId = hostId,
                remotePath = entry.path,
                allowFileProxy = networkConfig.allowFileProxy
            )
        }
        val channelLabel = when {
            activeChannel == "direct" && !status.localApiUrl.isNullOrBlank() -> "零中继直连流"
            activeChannel == "proxy" -> "应急代理流"
            else -> "直连通道"
        }
        FilePreviewDialog(
            entry = entry,
            siblingEntries = sortedSiblings,
            previewKind = previewKind,
            streamUrl = streamUrl,
            fallbackStreamUrl = fallbackStreamUrl,
            channelLabel = channelLabel,
            authToken = masterToken,
            activeChannel = activeChannel,
            hostId = hostId,
            status = status,
            controllerUrl = controllerUrl,
            allowFileProxy = networkConfig.allowFileProxy,
            bindStore = bindStore,
            onSelectEntry = { previewEntry = it },
            onDownload = {
                pullRemoteFile(entry.path)
            },
            onDismiss = { previewEntry = null },
            onNotify = onNotify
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
private fun SettingsAccordionCard(
    icon: ImageVector,
    iconTint: Color,
    iconBg: Color,
    title: String,
    summary: String,
    expanded: Boolean,
    onToggle: () -> Unit,
    badgeText: String? = null,
    badgeColor: Color = D1Cobalt,
    badgeBg: Color = D1CobaltSoft,
    content: @Composable () -> Unit
) {
    D1SurfaceCard {
        Column(modifier = Modifier.fillMaxWidth()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clickable(onClick = onToggle)
                    .padding(horizontal = 16.dp, vertical = 14.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp)
            ) {
                Surface(
                    shape = RoundedCornerShape(10.dp),
                    color = iconBg,
                    modifier = Modifier.size(34.dp)
                ) {
                    Box(contentAlignment = Alignment.Center) {
                        Icon(
                            imageVector = icon,
                            contentDescription = null,
                            tint = iconTint,
                            modifier = Modifier.size(18.dp)
                        )
                    }
                }
                Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp)
                    ) {
                        Text(
                            text = title,
                            fontSize = 15.sp,
                            fontWeight = FontWeight.SemiBold,
                            color = D1InkPrimary,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis
                        )
                        if (!badgeText.isNullOrBlank()) {
                            Surface(
                                shape = RoundedCornerShape(999.dp),
                                color = badgeBg
                            ) {
                                Text(
                                    text = badgeText,
                                    fontSize = 10.sp,
                                    fontWeight = FontWeight.SemiBold,
                                    color = badgeColor,
                                    style = TnumStyle,
                                    modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp)
                                )
                            }
                        }
                    }
                    Text(
                        text = summary,
                        fontSize = 12.sp,
                        color = D1InkSecondary,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        style = TnumStyle
                    )
                }
                Icon(
                    imageVector = if (expanded) Icons.Rounded.ExpandLess else Icons.Rounded.ExpandMore,
                    contentDescription = if (expanded) "收起" else "展开",
                    tint = D1InkMuted,
                    modifier = Modifier.size(20.dp)
                )
            }
            AnimatedVisibility(visible = expanded) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(start = 16.dp, end = 16.dp, bottom = 16.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp)
                ) {
                    HorizontalDivider(color = D1Border, thickness = 0.5.dp)
                    content()
                }
            }
        }
    }
}

@Composable
private fun ProfileTab(
    themeMode: String,
    onThemeModeChange: (String) -> Unit,
    controllerUrl: String,
    hasToken: Boolean,
    isBoundVerified: Boolean,
    deviceId: String,
    status: P2pStatus,
    isTunModeRequested: Boolean,
    vpnPermissionNeeded: Boolean,
    isVpnRunning: Boolean,
    tunDisplayIp: String,
    onRequestTunPermission: () -> Unit,
    enableVpnMode: Boolean,
    onToggleVpnMode: (Boolean) -> Unit,
    enableFec: Boolean,
    onToggleFec: (Boolean) -> Unit,
    allowFileProxy: Boolean,
    onToggleFileProxy: (Boolean) -> Unit,
    hasAllFilesPermission: Boolean,
    sharedRoots: List<String>,
    onOpenStoragePermissionSettings: () -> Unit,
    keepaliveState: KeepaliveState,
    isWakeLockHeld: Boolean,
    isWifiLockHeld: Boolean,
    isWifiLockLowLatency: Boolean,
    onRequestBatteryExemption: () -> Unit,
    onRequestNotificationPermission: () -> Unit,
    onOpenOemBackgroundSettings: () -> Unit,
    onConfirmOemBackground: () -> Unit,
    isRefreshingMetrics: Boolean,
    isReconnecting: Boolean,
    onScanBind: () -> Unit,
    onManualBind: () -> Unit,
    onDisconnectBind: () -> Unit,
    onConnectTunnel: () -> Unit,
    onStopTunnel: () -> Unit,
    onTriggerReconnect: () -> Unit,
    onRefreshMetrics: () -> Unit,
    activeHostName: String,
    defaultHomeDir: String?,
    onClearDefaultHomeDir: () -> Unit,
    availableUpdate: AppUpdateInfo?,
    updateStatusText: String,
    isCheckingUpdate: Boolean,
    onCheckUpdate: () -> Unit,
    onOpenUpdateDialog: () -> Unit
) {
    val isBound = controllerUrl.isNotBlank() && hasToken
    var controllerExpanded by remember { mutableStateOf(true) }
    var updateExpanded by remember { mutableStateOf(false) }
    var transferExpanded by remember { mutableStateOf(false) }
    var keepaliveExpanded by remember { mutableStateOf(false) }
    var advancedExpanded by remember { mutableStateOf(false) }

    val primaryStatusLink = status.links.firstOrNull { it.isConnected }
        ?: status.links.firstOrNull { it.isPunching }
        ?: status.links.firstOrNull()
    val primaryBadge = if (primaryStatusLink != null) {
        resolveHostLinkDisplay(hostOnline = true, statusLink = primaryStatusLink, controllerLink = null)
    } else {
        null
    }
    val pathText = when {
        primaryStatusLink != null && primaryStatusLink.isConnected -> when (primaryStatusLink.pathKind.lowercase(Locale.US)) {
            "direct_lan" -> "局域网直连"
            "direct_ipv6" -> "IPv6 直连"
            "punch_ipv4" -> "IPv4 打洞直连"
            "direct_ipv4" -> "IPv4 直连"
            else -> "直连已建立"
        }
        primaryStatusLink != null && primaryStatusLink.isPunching -> primaryBadge?.label ?: "打洞中…"
        status.peerAddr != null && status.peerAddr.count { it == ':' } > 1 -> "IPv6 直连"
        status.peerAddr != null -> "IPv4 直连"
        else -> "未直连"
    }
    val rttDisplay = when {
        primaryStatusLink != null && primaryStatusLink.isPunching -> "--"
        primaryStatusLink != null && primaryStatusLink.isConnected ->
            primaryStatusLink.rttMs?.takeIf { it > 0.0 && it.isFinite() }?.let { String.format(Locale.US, "%.1f ms", it) }
                ?: status.stats?.rttMs?.takeIf { it > 0.0 && it.isFinite() }?.let { String.format(Locale.US, "%.1f ms", it) }
                ?: "--"
        else -> status.stats?.rttMs?.takeIf { it > 0.0 && it.isFinite() }?.let { String.format(Locale.US, "%.1f ms", it) } ?: "--"
    }
    val rtoDisplay = status.stats?.currentRtoMs?.takeIf { it > 0.0 && it.isFinite() }
        ?.let { String.format(Locale.US, "%.0f ms", it) } ?: "--"
    val fecRecovered = status.stats?.udpFecRecovered ?: 0L
    val fecSent = status.stats?.udpFecSent ?: 0L

    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(horizontal = 16.dp, vertical = 16.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp)
    ) {
        item {
            Column(modifier = Modifier.padding(horizontal = 2.dp, vertical = 2.dp)) {
                Text(
                    text = "设置",
                    fontSize = 26.sp,
                    fontWeight = FontWeight.Bold,
                    color = D1InkPrimary
                )
                Text(
                    text = "零中继端到端加密 · v${BuildConfig.VERSION_NAME}",
                    fontSize = 12.sp,
                    color = D1InkSecondary,
                    style = TnumStyle
                )
            }
        }

        // Theme Mode Switcher (system / light / dark)
        item {
            D1SurfaceCard {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 14.dp, vertical = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp)
                ) {
                    Surface(
                        shape = RoundedCornerShape(10.dp),
                        color = D1CobaltSoft,
                        modifier = Modifier.size(34.dp)
                    ) {
                        Box(contentAlignment = Alignment.Center) {
                            Icon(
                                imageVector = Icons.Rounded.Palette,
                                contentDescription = null,
                                tint = D1Cobalt,
                                modifier = Modifier.size(18.dp)
                            )
                        }
                    }
                    Text(
                        text = "外观",
                        fontSize = 14.sp,
                        fontWeight = FontWeight.SemiBold,
                        color = D1InkPrimary
                    )
                    Spacer(Modifier.weight(1f))
                    Surface(
                        shape = RoundedCornerShape(10.dp),
                        color = D1Canvas,
                        border = BorderStroke(0.5.dp, D1Border)
                    ) {
                        Row(modifier = Modifier.padding(2.dp)) {
                            listOf("system" to "跟随系统", "light" to "浅色", "dark" to "深色").forEach { (key, label) ->
                                val active = themeMode == key
                                Surface(
                                    shape = RoundedCornerShape(8.dp),
                                    color = if (active) D1Card else Color.Transparent,
                                    shadowElevation = if (active) 1.dp else 0.dp,
                                    modifier = Modifier.clickable { onThemeModeChange(key) }
                                ) {
                                    Text(
                                        text = label,
                                        fontSize = 11.sp,
                                        fontWeight = if (active) FontWeight.SemiBold else FontWeight.Normal,
                                        color = if (active) D1Cobalt else D1InkSecondary,
                                        modifier = Modifier.padding(horizontal = 9.dp, vertical = 5.dp)
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }

        if (isBound && (isTunModeRequested || isVpnRunning)) {
            item {
                TunVirtualNicBanner(
                    isTunModeRequested = isTunModeRequested,
                    vpnPermissionNeeded = vpnPermissionNeeded,
                    isVpnRunning = isVpnRunning,
                    tunDisplayIp = tunDisplayIp,
                    tunError = status.tunError,
                    onRequestTunPermission = onRequestTunPermission,
                    horizontalPadding = 0.dp
                )
            }
        }

        // 1. 连接与控制中心 (default expanded)
        item {
            SettingsAccordionCard(
                icon = if (isBoundVerified) Icons.Rounded.Link else Icons.Rounded.LinkOff,
                iconTint = if (isBoundVerified) D1Green else D1InkMuted,
                iconBg = if (isBoundVerified) D1GreenSoft else D1SlateSoft,
                title = "连接与控制中心",
                summary = when {
                    isBoundVerified -> controllerUrl.ifBlank { "已连接" }
                    isBound -> "已绑定 · 待校验"
                    else -> "未绑定控制中心"
                },
                badgeText = if (isBoundVerified) "已连接" else null,
                badgeColor = D1Green,
                badgeBg = D1GreenSoft,
                expanded = controllerExpanded,
                onToggle = { controllerExpanded = !controllerExpanded }
            ) {
                MetricRow("本机设备 ID", deviceId)
                MetricRow("Master Token", if (hasToken) "本地已保存" else "未配置")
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
                        border = BorderStroke(0.75.dp, D1Border)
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

        // 2. 版本与更新
        item {
            SettingsAccordionCard(
                icon = Icons.Rounded.SystemUpdate,
                iconTint = if (availableUpdate != null) D1Cobalt else D1InkSecondary,
                iconBg = if (availableUpdate != null) D1CobaltSoft else D1SlateSoft,
                title = "版本与更新",
                summary = "v${BuildConfig.VERSION_NAME} (${BuildConfig.VERSION_CODE}) · $updateStatusText",
                badgeText = if (availableUpdate != null) "有新版本" else "v${BuildConfig.VERSION_NAME}",
                badgeColor = if (availableUpdate != null) D1Cobalt else D1InkSecondary,
                badgeBg = if (availableUpdate != null) D1CobaltSoft else D1SlateSoft,
                expanded = updateExpanded,
                onToggle = { updateExpanded = !updateExpanded }
            ) {
                MetricRow("当前版本", "v${BuildConfig.VERSION_NAME} (${BuildConfig.VERSION_CODE})")
                MetricRow("内核版本", status.version.ifBlank { "-" })
                Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    OutlinedButton(
                        onClick = onCheckUpdate,
                        enabled = !isCheckingUpdate,
                        modifier = Modifier.weight(1f),
                        shape = RoundedCornerShape(12.dp),
                        border = BorderStroke(0.75.dp, D1Border)
                    ) {
                        if (isCheckingUpdate) {
                            CircularProgressIndicator(
                                modifier = Modifier.size(14.dp),
                                strokeWidth = 2.dp,
                                color = D1Cobalt
                            )
                            Spacer(Modifier.width(6.dp))
                        }
                        Text(
                            text = if (isCheckingUpdate) "检查中…" else "检查更新",
                            fontSize = 13.sp,
                            color = D1InkPrimary,
                            fontWeight = FontWeight.Medium
                        )
                    }
                    if (availableUpdate != null) {
                        Button(
                            onClick = onOpenUpdateDialog,
                            modifier = Modifier.weight(1f),
                            shape = RoundedCornerShape(12.dp),
                            colors = ButtonDefaults.buttonColors(containerColor = D1Cobalt)
                        ) {
                            Text("更新至 v${availableUpdate.versionName}", fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
                        }
                    }
                }
            }
        }

        // 3. 传输与主目录
        item {
            SettingsAccordionCard(
                icon = Icons.Rounded.FolderOpen,
                iconTint = D1Cobalt,
                iconBg = D1CobaltSoft,
                title = "传输与主目录",
                summary = defaultHomeDir?.let { "主目录：$it" }
                    ?: if (hasAllFilesPermission) "已共享手机存储 · ${sharedRoots.size} 目录" else "仅共享应用目录",
                expanded = transferExpanded,
                onToggle = { transferExpanded = !transferExpanded }
            ) {
                Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth()) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text("应急文件代理", fontSize = 14.sp, fontWeight = FontWeight.Medium, color = D1InkPrimary)
                        Text("直连未通时经控制中心内存流转发（默认关闭）", fontSize = 12.sp, color = D1InkSecondary)
                    }
                    Spacer(Modifier.width(8.dp))
                    Switch(
                        checked = allowFileProxy,
                        onCheckedChange = onToggleFileProxy,
                        colors = SwitchDefaults.colors(
                            checkedThumbColor = Color.White,
                            checkedTrackColor = D1Amber,
                            uncheckedThumbColor = Color.White,
                            uncheckedTrackColor = D1Border
                        )
                    )
                }
                HorizontalDivider(color = D1Border, thickness = 0.5.dp)
                Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth()) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = if (activeHostName.isNotBlank()) "主目录（$activeHostName）" else "默认主目录",
                            fontSize = 14.sp,
                            fontWeight = FontWeight.Medium,
                            color = D1InkPrimary
                        )
                        Text(
                            text = defaultHomeDir ?: "未设置（在文件浏览器顶部可一键设为默认）",
                            fontSize = 12.sp,
                            color = D1InkSecondary,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis
                        )
                    }
                    if (!defaultHomeDir.isNullOrBlank()) {
                        TextButton(onClick = onClearDefaultHomeDir) {
                            Text("重置", fontSize = 12.sp, color = D1Danger)
                        }
                    }
                }
                HorizontalDivider(color = D1Border, thickness = 0.5.dp)
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = if (hasAllFilesPermission) "手机存储共享：已授权（${sharedRoots.size} 个目录）" else "手机存储共享：仅应用专属目录",
                        fontSize = 12.sp,
                        color = if (hasAllFilesPermission) D1Green else D1Amber,
                        fontWeight = FontWeight.Medium
                    )
                    OutlinedButton(
                        onClick = onOpenStoragePermissionSettings,
                        modifier = Modifier.fillMaxWidth(),
                        shape = RoundedCornerShape(12.dp),
                        border = BorderStroke(0.75.dp, if (hasAllFilesPermission) D1Border else D1Cobalt)
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.FolderOpen,
                            contentDescription = null,
                            tint = if (hasAllFilesPermission) D1InkSecondary else D1Cobalt,
                            modifier = Modifier.size(16.dp)
                        )
                        Spacer(Modifier.width(6.dp))
                        Text(
                            text = if (hasAllFilesPermission) "管理全部文件访问权限" else "开启全部文件访问权限",
                            fontSize = 13.sp,
                            color = if (hasAllFilesPermission) D1InkPrimary else D1Cobalt,
                            fontWeight = FontWeight.Medium
                        )
                    }
                }
            }
        }

        // 4. 后台保活与权限
        item {
            SettingsAccordionCard(
                icon = Icons.Rounded.Shield,
                iconTint = if (keepaliveState.isFullyConfigured) D1Green else D1Amber,
                iconBg = if (keepaliveState.isFullyConfigured) D1GreenSoft else D1AmberSoft,
                title = "后台保活与权限",
                summary = if (keepaliveState.isFullyConfigured) "已就绪 · 切到 Moonlight 稳定不断连" else "建议开启电池白名单与后台保活",
                badgeText = if (keepaliveState.isFullyConfigured) "已就绪" else "待设置",
                badgeColor = if (keepaliveState.isFullyConfigured) D1Green else D1Amber,
                badgeBg = if (keepaliveState.isFullyConfigured) D1GreenSoft else D1AmberSoft,
                expanded = keepaliveExpanded,
                onToggle = { keepaliveExpanded = !keepaliveExpanded }
            ) {
                KeepaliveSettingsCard(
                    state = keepaliveState,
                    isWakeLockHeld = isWakeLockHeld,
                    isWifiLockHeld = isWifiLockHeld,
                    isWifiLockLowLatency = isWifiLockLowLatency,
                    onRequestBatteryExemption = onRequestBatteryExemption,
                    onRequestNotificationPermission = onRequestNotificationPermission,
                    onOpenOemBackgroundSettings = onOpenOemBackgroundSettings,
                    onConfirmOemBackground = onConfirmOemBackground
                )
            }
        }

        // 5. 诊断与高级
        item {
            val linkSummary = when {
                status.links.any { it.isConnected } -> "$pathText · RTT $rttDisplay"
                status.links.any { it.isPunching } -> "打洞探测中…"
                status.controllerConnected -> "信令在线 · 未直连"
                else -> UserFacingMessages.connectionStateLabel(status.state)
            }
            SettingsAccordionCard(
                icon = Icons.Rounded.Tune,
                iconTint = D1InkSecondary,
                iconBg = D1SlateSoft,
                title = "诊断与高级",
                summary = linkSummary,
                expanded = advancedExpanded,
                onToggle = { advancedExpanded = !advancedExpanded }
            ) {
                Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth()) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = if (enableVpnMode) "虚拟网卡 VPN 模式" else "免 VPN 端口转发（默认）",
                            fontSize = 14.sp,
                            fontWeight = FontWeight.Medium,
                            color = D1InkPrimary
                        )
                        Text(
                            text = if (enableVpnMode) "占用系统 VPN 槽位" else "与代理共存，不占用 VPN 槽位",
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
                            uncheckedTrackColor = D1Border
                        )
                    )
                }
                HorizontalDivider(color = D1Border, thickness = 0.5.dp)
                Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth()) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text("UDP XOR FEC (k=4)", fontSize = 14.sp, fontWeight = FontWeight.Medium, color = D1InkPrimary)
                        Text("弱网串流自动前向纠错", fontSize = 12.sp, color = D1InkSecondary)
                    }
                    Spacer(Modifier.width(8.dp))
                    Switch(
                        checked = enableFec,
                        onCheckedChange = onToggleFec,
                        colors = SwitchDefaults.colors(
                            checkedThumbColor = Color.White,
                            checkedTrackColor = D1Cobalt,
                            uncheckedThumbColor = Color.White,
                            uncheckedTrackColor = D1Border
                        )
                    )
                }
                HorizontalDivider(color = D1Border, thickness = 0.5.dp)

                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    MetricTile("路径", pathText, Modifier.weight(1f))
                    MetricTile("RTT", rttDisplay, Modifier.weight(1f))
                    MetricTile("RTO", rtoDisplay, Modifier.weight(1f))
                }

                MetricRow("信令通道", if (status.controllerConnected) "已连接" else "未连接")
                MetricRow(
                    "已直连对端",
                    if (status.connectedPeers.isEmpty()) "暂无" else status.connectedPeers.joinToString(", ")
                )
                MetricRow("FEC 纠错", "k=${if (enableFec) 4 else 0} · 发 $fecSent / 复 $fecRecovered")
                MetricRow("重传次数", "${status.stats?.retransmits ?: 0}")
                MetricRow("远端直连", primaryStatusLink?.peerAddr ?: status.peerAddr ?: "-")
                MetricRow("本地端点", primaryStatusLink?.localAddr ?: status.localAddr ?: "-")
                UserFacingMessages.lastErrorToChinese(status.lastError)?.let { friendlyErr ->
                    Text("最近错误：$friendlyErr", color = D1Danger, fontSize = 12.sp)
                }

                val isTunnelRunning = P2pForegroundService.isEngineActive() ||
                    status.state == "connected" ||
                    status.state == "connecting" ||
                    status.state == "awaiting_peer"
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Button(
                        onClick = if (isTunnelRunning) onStopTunnel else onConnectTunnel,
                        modifier = Modifier.weight(1f),
                        shape = RoundedCornerShape(12.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = if (isTunnelRunning) D1Danger else D1Cobalt
                        )
                    ) {
                        Text(if (isTunnelRunning) "断开" else "启动", fontSize = 12.sp)
                    }
                    OutlinedButton(
                        onClick = onTriggerReconnect,
                        enabled = !isReconnecting,
                        modifier = Modifier.weight(1f),
                        shape = RoundedCornerShape(12.dp),
                        border = BorderStroke(0.75.dp, D1Border)
                    ) {
                        if (isReconnecting) {
                            CircularProgressIndicator(modifier = Modifier.size(14.dp), strokeWidth = 2.dp, color = D1Cobalt)
                        } else {
                            Icon(Icons.Rounded.RestartAlt, contentDescription = null, modifier = Modifier.size(15.dp), tint = D1Cobalt)
                        }
                        Spacer(Modifier.width(4.dp))
                        Text(if (isReconnecting) "重连中" else "重连", fontSize = 12.sp, color = D1Cobalt)
                    }
                    OutlinedButton(
                        onClick = onRefreshMetrics,
                        enabled = !isRefreshingMetrics,
                        modifier = Modifier.weight(1f),
                        shape = RoundedCornerShape(12.dp),
                        border = BorderStroke(0.75.dp, D1Border)
                    ) {
                        if (isRefreshingMetrics) {
                            CircularProgressIndicator(modifier = Modifier.size(14.dp), strokeWidth = 2.dp, color = D1Cobalt)
                        } else {
                            Icon(Icons.Rounded.Refresh, contentDescription = null, modifier = Modifier.size(15.dp), tint = D1InkSecondary)
                        }
                        Spacer(Modifier.width(4.dp))
                        Text(if (isRefreshingMetrics) "刷新中" else "刷新", fontSize = 12.sp, color = D1InkPrimary)
                    }
                }
            }
        }

        // Crisp Zero-Relay Security Footer
        item {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 6.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                Icon(Icons.Rounded.VerifiedUser, contentDescription = null, tint = D1Green, modifier = Modifier.size(16.dp))
                Text(
                    text = "Zero-Relay P2P 端到端加密 · 音视频绝不经服务器中继",
                    fontSize = 11.sp,
                    color = D1InkMuted
                )
            }
        }
    }
}

@Composable
private fun AppUpdateDialog(
    info: AppUpdateInfo,
    onDismiss: () -> Unit,
    onNotify: (String, Boolean) -> Unit
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var isDownloading by remember { mutableStateOf(false) }
    var progressPct by remember { mutableIntStateOf(0) }
    var progressDetail by remember { mutableStateOf("") }
    var errorText by remember { mutableStateOf<String?>(null) }

    AlertDialog(
        onDismissRequest = { if (!isDownloading) onDismiss() },
        containerColor = D1Card,
        shape = RoundedCornerShape(18.dp),
        title = {
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    text = "发现新版本 v${info.versionName}",
                    fontSize = 17.sp,
                    fontWeight = FontWeight.Bold,
                    color = D1InkPrimary
                )
                Text(
                    text = if (info.source == "controller") "来自控制中心推送" else "来自 GitHub Release",
                    fontSize = 11.sp,
                    color = D1InkMuted
                )
            }
        },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                if (info.changelog.isNotBlank()) {
                    Text(
                        text = info.changelog.take(500),
                        fontSize = 12.sp,
                        color = D1InkSecondary,
                        lineHeight = 18.sp
                    )
                } else {
                    Text(
                        text = "包含体验优化与稳定性修复，建议立即更新。",
                        fontSize = 12.sp,
                        color = D1InkSecondary
                    )
                }
                if (isDownloading) {
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        LinearProgressIndicator(
                            progress = { (progressPct / 100f).coerceIn(0f, 1f) },
                            modifier = Modifier
                                .fillMaxWidth()
                                .height(5.dp)
                                .clip(RoundedCornerShape(999.dp)),
                            color = D1Cobalt,
                            trackColor = D1CobaltSoft
                        )
                        Text(
                            text = if (progressDetail.isNotBlank()) progressDetail else "正在下载安装包… $progressPct%",
                            fontSize = 11.sp,
                            color = D1Cobalt,
                            style = TnumStyle
                        )
                    }
                }
                errorText?.let { err ->
                    Text(text = err, fontSize = 12.sp, color = D1Danger)
                }
            }
        },
        confirmButton = {
            Button(
                onClick = {
                    if (isDownloading) return@Button
                    if (info.sha256.trim().length != 64) {
                        runCatching {
                            val browserIntent = Intent(Intent.ACTION_VIEW, Uri.parse(info.downloadUrl)).apply {
                                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                            }
                            context.startActivity(browserIntent)
                            onDismiss()
                        }.onFailure { err ->
                            val msg = "无法打开下载链接：${err.message ?: "请手动前往发布页下载"}"
                            errorText = msg
                            onNotify(msg, true)
                        }
                        return@Button
                    }
                    errorText = null
                    isDownloading = true
                    progressPct = 0
                    scope.launch {
                        val destFile = File(File(context.cacheDir, "updates"), "p2p-remote-update.apk")
                        val res = ControllerClient.downloadUpdateApk(
                            downloadUrl = info.downloadUrl,
                            destFile = destFile,
                            expectedSha256 = info.sha256,
                            onProgress = { done, total ->
                                val pct = if (total > 0L) ((done * 100L) / total).toInt().coerceIn(0, 100) else 0
                                progressPct = pct
                                progressDetail = if (total > 0L) {
                                    "${formatBytes(done)} / ${formatBytes(total)} ($pct%)"
                                } else {
                                    formatBytes(done)
                                }
                            }
                        )
                        isDownloading = false
                        res.onSuccess { apkFile ->
                            runCatching {
                                val uri = FileProvider.getUriForFile(
                                    context,
                                    "${context.packageName}.fileprovider",
                                    apkFile
                                )
                                val installIntent = Intent(Intent.ACTION_VIEW).apply {
                                    setDataAndType(uri, "application/vnd.android.package-archive")
                                    addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                                }
                                context.startActivity(installIntent)
                                onDismiss()
                            }.onFailure { err ->
                                val msg = "启动安装器失败：${err.message ?: "请授予安装未知应用权限"}"
                                errorText = msg
                                onNotify(msg, true)
                            }
                        }.onFailure { err ->
                            errorText = err.message ?: "下载安装包失败"
                        }
                    }
                },
                enabled = !isDownloading,
                shape = RoundedCornerShape(12.dp),
                colors = ButtonDefaults.buttonColors(containerColor = D1Cobalt)
            ) {
                Text(if (isDownloading) "下载中…" else "下载并安装", fontWeight = FontWeight.SemiBold)
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss, enabled = !isDownloading) {
                Text("稍后", color = D1InkSecondary)
            }
        }
    )
}

@Composable
private fun KeepaliveSettingsCard(
    state: KeepaliveState,
    isWakeLockHeld: Boolean,
    isWifiLockHeld: Boolean,
    isWifiLockLowLatency: Boolean,
    onRequestBatteryExemption: () -> Unit,
    onRequestNotificationPermission: () -> Unit,
    onOpenOemBackgroundSettings: () -> Unit,
    onConfirmOemBackground: () -> Unit
) {
    val readiness = KeepaliveAdvisor.evaluateReadiness(state)
    val fullyConfirmed = readiness == KeepaliveReadiness.READY
    val lockHeld = isWakeLockHeld || isWifiLockHeld
    val lockStatus = when {
        isWakeLockHeld && isWifiLockHeld && isWifiLockLowLatency -> "唤醒锁 + Wi-Fi 锁已持有（系统仍可能限制）"
        isWakeLockHeld && isWifiLockHeld -> "唤醒锁 + Wi-Fi 锁已持有"
        isWakeLockHeld -> "仅唤醒锁已持有"
        else -> "未运行（待机）"
    }
    val headerSubtitle = when (readiness) {
        KeepaliveReadiness.SYSTEM_NOT_READY -> "系统项未完成：请先开启电池优化白名单与保活通知"
        KeepaliveReadiness.OEM_UNCONFIRMED -> "系统项已开启 · 还差你手动确认厂商后台限制"
        KeepaliveReadiness.READY -> "系统项已开启，厂商限制已由你确认；被系统强杀或极端省电时仍可能中断"
    }

    D1SurfaceCard {
        Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                Surface(
                    shape = RoundedCornerShape(10.dp),
                    color = if (fullyConfirmed) D1GreenSoft else D1AmberSoft,
                    modifier = Modifier.size(36.dp)
                ) {
                    Box(contentAlignment = Alignment.Center) {
                        Icon(
                            imageVector = Icons.Rounded.Shield,
                            contentDescription = null,
                            tint = if (fullyConfirmed) D1Green else D1Amber,
                            modifier = Modifier.size(19.dp)
                        )
                    }
                }
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = "后台保活与防断连",
                        fontSize = 14.sp,
                        fontWeight = FontWeight.SemiBold,
                        color = D1InkPrimary
                    )
                    Text(
                        text = headerSubtitle,
                        fontSize = 12.sp,
                        color = if (fullyConfirmed) D1Green else D1Amber,
                        lineHeight = 16.sp
                    )
                }
            }

            Text(
                text = "系统已验证（可自动检测）",
                fontSize = 11.sp,
                fontWeight = FontWeight.SemiBold,
                color = D1InkSecondary
            )
            KeepaliveStatusPillRow(
                label = "电池优化白名单",
                statusText = when {
                    state.batteryOptimizationIgnored -> "已豁免"
                    state.batteryWhitelistConfirmed -> "已手动确认"
                    else -> "未豁免"
                },
                isOk = state.effectiveBatteryReady,
                actionText = when {
                    state.batteryOptimizationIgnored -> null
                    state.batteryWhitelistConfirmed -> "去检查"
                    else -> "去开启"
                },
                onAction = onRequestBatteryExemption
            )
            KeepaliveStatusPillRow(
                label = "前台保活通知",
                statusText = if (state.notificationsEnabled) "已开启" else "未开启",
                isOk = state.notificationsEnabled,
                actionText = if (state.notificationsEnabled) null else "去开启",
                onAction = onRequestNotificationPermission
            )

            HorizontalDivider(color = D1Border, thickness = 0.5.dp)

            Text(
                text = "需你手动确认（系统无法读取）",
                fontSize = 11.sp,
                fontWeight = FontWeight.SemiBold,
                color = D1InkSecondary
            )
            KeepaliveStatusPillRow(
                label = "厂商自启动 / 后台限制",
                statusText = if (state.oemBackgroundConfirmed) "已手动确认" else "待确认",
                isOk = state.oemBackgroundConfirmed,
                actionText = "打开设置",
                onAction = onOpenOemBackgroundSettings
            )

            Surface(
                shape = RoundedCornerShape(10.dp),
                color = D1Canvas,
                border = BorderStroke(0.5.dp, D1Border),
                modifier = Modifier.fillMaxWidth()
            ) {
                Column(
                    modifier = Modifier.padding(10.dp),
                    verticalArrangement = Arrangement.spacedBy(3.dp)
                ) {
                    Text(
                        text = "${state.oemInfo.displayName} · 后台提示",
                        fontSize = 11.sp,
                        fontWeight = FontWeight.SemiBold,
                        color = D1InkPrimary
                    )
                    Text(
                        text = state.oemInfo.guideSteps,
                        fontSize = 11.sp,
                        color = D1InkSecondary,
                        lineHeight = 16.sp
                    )
                }
            }

            val allConfirmed = state.oemBackgroundConfirmed && state.effectiveBatteryReady
            OutlinedButton(
                onClick = onConfirmOemBackground,
                enabled = !allConfirmed,
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(12.dp),
                border = BorderStroke(1.dp, if (allConfirmed) D1Border else D1Cobalt)
            ) {
                Text(
                    text = if (allConfirmed) "已确认完成电池白名单与后台设置" else "我已按步骤完成设置，手动确认",
                    fontSize = 12.sp,
                    color = if (allConfirmed) D1InkSecondary else D1Cobalt,
                    fontWeight = FontWeight.SemiBold
                )
            }

            KeepaliveStatusPillRow(
                label = "后台唤醒锁（应急保活）",
                statusText = lockStatus,
                isOk = lockHeld,
                actionText = null,
                onAction = {}
            )
            Text(
                text = if (state.lowLatencyWifiLockSupported) {
                    "提示：Wi-Fi 低延迟锁仅在屏幕点亮且本应用位于前台时生效，切到 Moonlight 后不能保证低延迟；真正可依赖的是电池白名单、通知与前台服务。"
                } else {
                    "提示：本机不支持低延迟 Wi-Fi 锁；请优先完成电池白名单、通知与厂商后台设置。"
                },
                fontSize = 11.sp,
                color = D1InkSecondary,
                lineHeight = 16.sp
            )

            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedButton(
                    onClick = onRequestBatteryExemption,
                    modifier = Modifier.weight(1f),
                    shape = RoundedCornerShape(12.dp),
                    border = BorderStroke(1.dp, if (state.effectiveBatteryReady) D1Border else D1Cobalt)
                ) {
                    Text(
                        text = if (state.effectiveBatteryReady) "电池策略" else "豁免电池优化",
                        fontSize = 12.sp,
                        color = if (state.effectiveBatteryReady) D1InkPrimary else D1Cobalt,
                        fontWeight = FontWeight.SemiBold,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis
                    )
                }
                OutlinedButton(
                    onClick = onOpenOemBackgroundSettings,
                    modifier = Modifier.weight(1f),
                    shape = RoundedCornerShape(12.dp),
                    border = BorderStroke(1.dp, D1Border)
                ) {
                    Text(
                        text = "系统后台设置",
                        fontSize = 12.sp,
                        color = D1InkPrimary,
                        fontWeight = FontWeight.Medium,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis
                    )
                }
            }
        }
    }
}

@Composable
private fun KeepaliveStatusPillRow(
    label: String,
    statusText: String,
    isOk: Boolean,
    actionText: String?,
    onAction: () -> Unit
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp)
    ) {
        Text(
            text = label,
            fontSize = 12.sp,
            color = D1InkSecondary,
            modifier = Modifier.weight(1f)
        )
        Surface(
            shape = RoundedCornerShape(999.dp),
            color = if (isOk) D1GreenSoft else D1AmberSoft
        ) {
            Text(
                text = statusText,
                fontSize = 11.sp,
                fontWeight = FontWeight.SemiBold,
                color = if (isOk) D1Green else D1Amber,
                modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp)
            )
        }
        if (actionText != null) {
            Text(
                text = actionText,
                fontSize = 11.sp,
                fontWeight = FontWeight.SemiBold,
                color = D1Cobalt,
                modifier = Modifier
                    .clip(RoundedCornerShape(6.dp))
                    .clickable(onClick = onAction)
                    .padding(horizontal = 4.dp, vertical = 2.dp)
            )
        }
    }
}

@Composable
private fun MoonlightAddressDialog(
    hostName: String,
    isDirectConnected: Boolean,
    sunshineReachable: Boolean?,
    detectedClient: MoonlightClientInfo?,
    keepaliveState: KeepaliveState,
    onSetupKeepalive: () -> Unit,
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
                    border = BorderStroke(1.dp, D1CobaltBorder),
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Column(
                        modifier = Modifier.padding(14.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(4.dp)
                    ) {
                        Text("在 Moonlight 手动添加地址", fontSize = 11.sp, color = D1Cobalt)
                        Text(
                            text = "127.0.0.1:47989",
                            fontSize = 24.sp,
                            fontWeight = FontWeight.Bold,
                            fontFamily = FontFamily.Monospace,
                            color = D1InkPrimary,
                            style = TnumStyle
                        )
                    }
                }
                Text(
                    text = if (detectedClient != null) {
                        "已检测到客户端：${detectedClient.appLabel}"
                    } else {
                        "未检测到 Moonlight / Artemis，请先安装后再打开"
                    },
                    fontSize = 11.sp,
                    fontWeight = FontWeight.Medium,
                    color = if (detectedClient != null) D1Green else D1Amber
                )
                Text(
                    text = when {
                        isDirectConnected && sunshineReachable == true -> "✓ 已检测到 Sunshine（127.0.0.1:47989 可达），可直接添加并配对。"
                        isDirectConnected -> "直连隧道已建立，正在等待或探测 127.0.0.1:47989。"
                        else -> "正在自动打洞建立直连隧道，你可以先复制 127.0.0.1:47989 并打开 Moonlight。"
                    },
                    fontSize = 12.sp,
                    color = if (isDirectConnected && sunshineReachable == true) D1Green else D1InkSecondary
                )
                if (!keepaliveState.isFullyConfigured) {
                    Surface(
                        shape = RoundedCornerShape(10.dp),
                        color = D1AmberSoft,
                        border = BorderStroke(1.dp, D1AmberBorder),
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable(onClick = onSetupKeepalive)
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            Icon(
                                imageVector = Icons.Rounded.WarningAmber,
                                contentDescription = null,
                                tint = D1Amber,
                                modifier = Modifier.size(16.dp)
                            )
                            Text(
                                text = "后台保活尚未完全确认，切到 Moonlight 容易断连 → 点此一键设置",
                                fontSize = 11.sp,
                                fontWeight = FontWeight.SemiBold,
                                color = D1Amber,
                                lineHeight = 15.sp,
                                modifier = Modifier.weight(1f)
                            )
                        }
                    }
                }
                Text(
                    text = "提示：在 Moonlight 点右上角「+」手动输入 127.0.0.1:47989（自动发现不支持本机回环地址），首次配对需在电脑 Sunshine 输入 4 位 PIN。",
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

@Composable
private fun BindConfirmDialog(
    payload: BindPayload,
    boundControllerUrl: String,
    boundTokenFingerprint: String,
    hasExistingBind: Boolean,
    isVerifying: Boolean,
    onConfirm: () -> Unit,
    onDismiss: () -> Unit
) {
    var replaceStep by remember(payload) { mutableStateOf(false) }
    val isHttps = payload.controllerUrl.startsWith("https://", ignoreCase = true)
    val newFingerprint = UserFacingMessages.tokenFingerprint(payload.token)

    AlertDialog(
        onDismissRequest = { if (!isVerifying) onDismiss() },
        containerColor = D1Card,
        title = {
            Text(
                text = if (replaceStep) "替换现有控制中心？" else "确认绑定控制中心",
                fontWeight = FontWeight.Bold,
                color = D1InkPrimary
            )
        },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                if (replaceStep) {
                    Text(
                        text = "当前已绑定：$boundControllerUrl（Token 指纹 $boundTokenFingerprint）。",
                        fontSize = 13.sp,
                        color = D1InkSecondary,
                        lineHeight = 18.sp
                    )
                    Text(
                        text = "替换为：${payload.controllerUrl}（Token 指纹 $newFingerprint）。确认后旧绑定会被覆盖，隧道将改用新的控制中心。",
                        fontSize = 13.sp,
                        color = D1InkPrimary,
                        lineHeight = 18.sp
                    )
                    Surface(
                        color = D1AmberSoft,
                        shape = RoundedCornerShape(10.dp),
                        border = BorderStroke(1.dp, D1AmberBorder)
                    ) {
                        Text(
                            text = "请确认这是你本人发起的绑定。来源不明的链接可能尝试接管你的控制中心绑定。",
                            fontSize = 11.sp,
                            color = D1Amber,
                            lineHeight = 16.sp,
                            modifier = Modifier.padding(10.dp)
                        )
                    }
                } else {
                    Text(
                        text = "收到一个绑定控制中心的链接，请核对后再确认：",
                        fontSize = 13.sp,
                        color = D1InkSecondary
                    )
                    MetricRow("控制中心地址", payload.controllerUrl)
                    MetricRow("传输协议", if (isHttps) "HTTPS（加密）" else "HTTP（明文，不安全）")
                    MetricRow("Token 指纹", newFingerprint)
                    Text(
                        text = "完整 Token 不会在此显示，仅显示脱敏指纹用于核对。确认后才会写入本地绑定并开始同步。",
                        fontSize = 11.sp,
                        color = D1InkSecondary,
                        lineHeight = 16.sp
                    )
                    if (!isHttps) {
                        Surface(
                            color = D1AmberSoft,
                            shape = RoundedCornerShape(10.dp),
                            border = BorderStroke(1.dp, D1AmberBorder)
                        ) {
                            Text(
                                text = "警告：目标是明文 HTTP 地址，Token 与文件流量可能在局域网内被截获。如非局域网自托管，请取消并改用 HTTPS。",
                                fontSize = 11.sp,
                                color = D1Amber,
                                lineHeight = 16.sp,
                                modifier = Modifier.padding(10.dp)
                            )
                        }
                    }
                    if (hasExistingBind) {
                        Text(
                            text = "本机已绑定其他控制中心，下一步会再次确认替换。",
                            fontSize = 11.sp,
                            color = D1Amber,
                            lineHeight = 16.sp
                        )
                    }
                }
                if (isVerifying) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(14.dp),
                            strokeWidth = 2.dp,
                            color = D1Cobalt
                        )
                        Text("正在校验控制中心与 Token…", fontSize = 11.sp, color = D1InkSecondary)
                    }
                }
            }
        },
        confirmButton = {
            if (replaceStep) {
                Button(
                    onClick = { if (!isVerifying) onConfirm() },
                    enabled = !isVerifying,
                    colors = ButtonDefaults.buttonColors(containerColor = D1Amber)
                ) {
                    Text("替换现有控制中心")
                }
            } else {
                Button(
                    onClick = {
                        if (hasExistingBind) replaceStep = true else onConfirm()
                    },
                    enabled = !isVerifying,
                    colors = ButtonDefaults.buttonColors(containerColor = D1Cobalt)
                ) {
                    Text(if (hasExistingBind) "下一步：替换现有绑定" else "确认绑定")
                }
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss, enabled = !isVerifying) {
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
        modifier = modifier.border(0.5.dp, D1Border, RoundedCornerShape(16.dp)),
        shape = RoundedCornerShape(16.dp),
        color = D1Card,
        shadowElevation = 0.dp,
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

internal fun resolveHostVirtualIp(
    host: DeviceItem,
    networkConfig: NetworkConfig
): String? {
    val fromHost = host.virtualIp?.substringBefore('/')?.trim()?.takeIf { it.isNotEmpty() }
    if (fromHost != null) return fromHost
    return networkConfig.members
        .firstOrNull { it.deviceId == host.deviceId }
        ?.virtualIp
        ?.substringBefore('/')
        ?.trim()
        ?.takeIf { it.isNotEmpty() }
}

private fun findSelfStatusLink(status: P2pStatus, hostId: String): StatusLink? {
    if (hostId.isBlank()) return null
    return status.links.firstOrNull { it.peerDeviceId == hostId }
}

private fun findSelfControllerLink(
    links: List<LinkItem>,
    selfDeviceId: String,
    hostId: String
): LinkItem? {
    if (selfDeviceId.isBlank() || hostId.isBlank()) return null
    return links.firstOrNull {
        (it.fromDeviceId == selfDeviceId && it.toDeviceId == hostId) ||
            (it.fromDeviceId == hostId && it.toDeviceId == selfDeviceId)
    }
}

private fun resolveHostLinkDisplay(
    hostOnline: Boolean,
    statusLink: StatusLink?,
    controllerLink: LinkItem?
): HostLinkBadge {
    if (!hostOnline) {
        return HostLinkBadge(
            label = "离线",
            isConnected = false,
            isPunching = false,
            tone = BadgeTone.MUTED
        )
    }

    if (statusLink != null && statusLink.isConnected) {
        val rtt = statusLink.rttMs?.takeIf { it > 0.0 && it.isFinite() }
            ?: controllerLink?.rttMs?.takeIf { it > 0.0 && it.isFinite() }
        val rttSuffix = rtt?.let { String.format(Locale.US, " · %.0f ms", it) } ?: ""
        val pk = statusLink.pathKind.lowercase(Locale.US)
        val label = when (pk) {
            "direct_lan" -> "局域网直连$rttSuffix"
            "direct_ipv6" -> "IPv6 直连$rttSuffix"
            "punch_ipv4" -> "IPv4 打洞直连$rttSuffix"
            "direct_ipv4" -> "IPv4 直连$rttSuffix"
            else -> "直连已建立$rttSuffix"
        }
        return HostLinkBadge(
            label = label,
            isConnected = true,
            isPunching = false,
            rttMs = rtt,
            pathKind = statusLink.pathKind,
            tone = BadgeTone.GREEN
        )
    }

    if (statusLink == null && controllerLink != null && controllerLink.isConnected) {
        val rtt = controllerLink.rttMs.takeIf { it > 0.0 && it.isFinite() }
        val rttSuffix = rtt?.let { String.format(Locale.US, " · %.0f ms", it) } ?: ""
        val pk = controllerLink.pathKind.lowercase(Locale.US)
        val label = when (pk) {
            "direct_lan" -> "局域网直连$rttSuffix"
            "direct_ipv6" -> "IPv6 直连$rttSuffix"
            "punch_ipv4" -> "IPv4 打洞直连$rttSuffix"
            "direct_ipv4" -> "IPv4 直连$rttSuffix"
            else -> "直连已建立$rttSuffix"
        }
        return HostLinkBadge(
            label = label,
            isConnected = true,
            isPunching = false,
            rttMs = rtt,
            pathKind = controllerLink.pathKind,
            tone = BadgeTone.GREEN
        )
    }

    val controllerPunching = controllerLink != null && controllerLink.isPunching
    if ((statusLink != null && statusLink.isPunching) || controllerPunching) {
        val rawState = (statusLink?.state ?: controllerLink?.state ?: "").lowercase(Locale.US)
        val statusDetail = statusLink?.phaseDetail
        val ctrlDetail = controllerLink?.phaseDetail
        val rawDetail = when {
            !statusDetail.isNullOrBlank() -> statusDetail
            !ctrlDetail.isNullOrBlank() -> ctrlDetail
            else -> ""
        }
        val detail = if (rawDetail.isNotBlank()) {
            UserFacingMessages.phaseDetailToChinese(rawDetail, isPunching = true)
        } else {
            ""
        }
        val attempts = statusLink?.attemptCount ?: controllerLink?.attemptCount ?: 0
        val pk = (statusLink?.pathKind ?: controllerLink?.pathKind ?: "").lowercase(Locale.US)
        val label = when {
            rawState == "punching_ipv6" || pk.contains("ipv6") || rawDetail.contains("ipv6", ignoreCase = true) || rawDetail.contains("v6", ignoreCase = true) ->
                "IPv6 探测中…"
            rawState == "punching_ipv4" || pk.contains("ipv4") || rawDetail.contains("ipv4", ignoreCase = true) || rawDetail.contains("punch", ignoreCase = true) ->
                "IPv4 打洞中…"
            else -> "正在打洞中…"
        }
        return HostLinkBadge(
            label = label,
            isConnected = false,
            isPunching = true,
            phaseDetail = detail,
            attemptCount = attempts,
            rttMs = null,
            pathKind = statusLink?.pathKind ?: controllerLink?.pathKind ?: "",
            tone = BadgeTone.AMBER
        )
    }

    val rawFallbackDetail = statusLink?.phaseDetail?.takeIf { it.isNotBlank() }
        ?: controllerLink?.phaseDetail?.takeIf { it.isNotBlank() }
        ?: ""
    val fallbackDetail = if (rawFallbackDetail.isNotBlank()) {
        UserFacingMessages.phaseDetailToChinese(rawFallbackDetail, isPunching = false)
    } else {
        ""
    }
    val fallbackAttempts = statusLink?.attemptCount ?: controllerLink?.attemptCount ?: 0

    return HostLinkBadge(
        label = "仅控制中心在线（未直连）",
        isConnected = false,
        isPunching = false,
        phaseDetail = fallbackDetail,
        attemptCount = fallbackAttempts,
        tone = BadgeTone.BLUE_MUTED
    )
}

private fun detectInstalledMoonlightApps(context: Context): List<MoonlightClientInfo> {
    val pm = context.packageManager
    val found = LinkedHashMap<String, MoonlightClientInfo>()

    fun tryAddPackage(pkg: String, labelOverride: String? = null) {
        if (pkg.isBlank() || found.containsKey(pkg)) return
        val launch = runCatching { pm.getLaunchIntentForPackage(pkg) }.getOrNull()
        val appInfo = runCatching {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                pm.getApplicationInfo(pkg, PackageManager.ApplicationInfoFlags.of(0L))
            } else {
                @Suppress("DEPRECATION")
                pm.getApplicationInfo(pkg, 0)
            }
        }.getOrNull()
        if (launch != null || appInfo != null) {
            val label = labelOverride?.takeIf { it.isNotBlank() }
                ?: appInfo?.let { runCatching { pm.getApplicationLabel(it).toString() }.getOrNull() }
                ?: pkg
            found[pkg] = MoonlightClientInfo(packageName = pkg, appLabel = label)
        }
    }

    KNOWN_MOONLIGHT_PACKAGES.forEach { pkg -> tryAddPackage(pkg) }

    val mainIntent = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
    val resolveInfos = runCatching {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            pm.queryIntentActivities(mainIntent, PackageManager.ResolveInfoFlags.of(0L))
        } else {
            @Suppress("DEPRECATION")
            pm.queryIntentActivities(mainIntent, 0)
        }
    }.getOrDefault(emptyList())

    for (ri in resolveInfos) {
        val pkg = ri.activityInfo?.packageName ?: continue
        val lower = pkg.lowercase(Locale.US)
        if (lower.contains("limelight") || lower.contains("moonlight") || lower.contains("artemis")) {
            val label = runCatching { ri.loadLabel(pm).toString() }.getOrNull()
            tryAddPackage(pkg, label)
        }
    }

    return found.values.toList()
}

private fun hasAllFilesAccess(context: Context): Boolean {
    return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
        Environment.isExternalStorageManager()
    } else {
        ContextCompat.checkSelfPermission(
            context,
            Manifest.permission.READ_EXTERNAL_STORAGE
        ) == PackageManager.PERMISSION_GRANTED
    }
}

private fun openAllFilesAccessSettings(context: Context) {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
        val pkgIntent = Intent(
            Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION,
            Uri.parse("package:${context.packageName}")
        )
        if (runCatching { context.startActivity(pkgIntent) }.isSuccess) return
        val allIntent = Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION)
        if (runCatching { context.startActivity(allIntent) }.isSuccess) return
    }
    val detailsIntent = Intent(
        Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
        Uri.parse("package:${context.packageName}")
    )
    runCatching { context.startActivity(detailsIntent) }
}

private fun computeAndroidFsAllowedRoots(context: Context): List<String> {
    val roots = ArrayList<String>(2)
    if (hasAllFilesAccess(context)) {
        roots.add("/storage/emulated/0")
    }
    val extAppDir = context.getExternalFilesDir(null)?.absolutePath?.takeIf { it.isNotBlank() }
    if (extAppDir != null) {
        roots.add(extAppDir)
    } else {
        roots.add(context.filesDir.absolutePath)
    }
    return roots.distinct()
}

private fun isPathWindows(path: String, defaultIsWindows: Boolean): Boolean {
    val trimmed = path.trim()
    if (trimmed.startsWith("/")) return false
    if (trimmed.contains('\\')) return true
    if (trimmed.length >= 2 && trimmed[1] == ':' && trimmed[0].isLetter()) return true
    return defaultIsWindows
}

private fun normalizeFsPath(path: String): String {
    val trimmed = path.trim()
    return if (trimmed == "/" || (trimmed.length == 3 && trimmed[1] == ':' && trimmed[2] == '\\')) {
        trimmed
    } else {
        trimmed.trimEnd('/', '\\')
    }
}

private fun isTopLevelRoot(path: String, diskRoots: List<String>, defaultIsWindows: Boolean): Boolean {
    val norm = normalizeFsPath(path)
    if (norm.isEmpty() || norm == "/") return true
    if (norm.length in 2..3 && norm[1] == ':') return true
    if (diskRoots.any { normalizeFsPath(it).equals(norm, ignoreCase = true) }) {
        val parent = parentPath(path, isPathWindows(path, defaultIsWindows))
        val parentNorm = normalizeFsPath(parent)
        val hasAncestorRoot = diskRoots.any { r ->
            val rNorm = normalizeFsPath(r)
            !rNorm.equals(norm, ignoreCase = true) &&
                (parentNorm.equals(rNorm, ignoreCase = true) || parentNorm.startsWith("$rNorm/", ignoreCase = true) || parentNorm.startsWith("$rNorm\\", ignoreCase = true))
        }
        return !hasAncestorRoot
    }
    return false
}

private fun buildPathBreadcrumbs(path: String, isWindows: Boolean): List<PathCrumb> {
    val trimmed = path.trim()
    if (trimmed.isEmpty()) return emptyList()
    return if (isWindows) {
        val normalized = trimmed.replace('/', '\\')
        if (normalized.length >= 2 && normalized[1] == ':') {
            val drive = normalized.substring(0, 2)
            val rootPath = "$drive\\"
            val rest = normalized.substring(2).trim('\\')
            val crumbs = mutableListOf(PathCrumb(drive, rootPath))
            if (rest.isNotEmpty()) {
                var acc = drive
                for (part in rest.split('\\').filter { it.isNotEmpty() }) {
                    acc = "$acc\\$part"
                    crumbs.add(PathCrumb(part, acc))
                }
            }
            crumbs
        } else {
            val parts = normalized.split('\\').filter { it.isNotEmpty() }
            val crumbs = mutableListOf<PathCrumb>()
            var acc = ""
            for (part in parts) {
                acc = if (acc.isEmpty()) part else "$acc\\$part"
                crumbs.add(PathCrumb(part, acc))
            }
            crumbs
        }
    } else {
        val normalized = trimmed.replace('\\', '/')
        val parts = normalized.split('/').filter { it.isNotEmpty() }
        val crumbs = mutableListOf(PathCrumb("/", "/"))
        var acc = ""
        for (part in parts) {
            acc = "$acc/$part"
            crumbs.add(PathCrumb(part, acc))
        }
        crumbs
    }
}

private fun parseNativeError(raw: String): String? {
    val trimmed = raw.trim()
    if (!trimmed.startsWith("{")) return null
    return runCatching {
        val obj = JSONObject(trimmed)
        val err = obj.optString("error", "")
        val code = obj.optInt("error_code", -1)
        UserFacingMessages.transferErrorToChinese(err, if (code >= 0) code else null)
    }.getOrNull()
}

private fun discoverDirectShortcuts(
    handle: Long,
    hostId: String,
    roots: List<String>
): List<ShortcutEntry> {
    val shortcuts = ArrayList<ShortcutEntry>()
    val seen = HashSet<String>()

    fun addUnique(label: String, path: String, kind: String) {
        val key = path.trimEnd('/', '\\').lowercase(Locale.US)
        if (key.isNotEmpty() && seen.add(key)) {
            shortcuts.add(ShortcutEntry(label = label, path = path, kind = kind))
        }
    }

    fun listEntries(path: String): List<FileEntry> {
        val raw = runCatching { P2pNative.nativeFsListPeer(handle, hostId, path) }.getOrNull() ?: return emptyList()
        if (parseNativeError(raw) != null) return emptyList()
        return runCatching { P2pJsonParser.parseFileList(raw) }.getOrDefault(emptyList())
    }

    val winRoot = roots.firstOrNull {
        it.length >= 2 && it[0].equals('C', ignoreCase = true) && it[1] == ':'
    } ?: roots.firstOrNull { it.length >= 2 && it[1] == ':' }

    if (winRoot != null) {
        val drivePrefix = winRoot.trimEnd('\\', '/')
        val usersEntries = listEntries("$drivePrefix\\Users")
            .filter {
                it.isDir && it.name.lowercase(Locale.US) !in setOf(
                    "public", "default", "default user", "all users", "desktop.ini",
                    "appdata", "programdata", "temp", "tmp", "windows"
                )
            }
            .sortedBy { it.name.equals("administrator", ignoreCase = true) }

        val targetDirs = listOf(
            "Downloads" to ("下载" to "downloads"),
            "Desktop" to ("桌面" to "desktop"),
            "Documents" to ("文档" to "documents"),
            "Pictures" to ("图片" to "pictures")
        )
        var fallbackUser: Pair<String, String>? = null
        var matchedUser = false
        for (user in usersEntries.take(6)) {
            val subEntries = listEntries(user.path).filter { it.isDir }
            if (subEntries.isEmpty()) continue
            val matchedTargets = targetDirs.mapNotNull { (dirName, meta) ->
                subEntries.firstOrNull { it.name.equals(dirName, ignoreCase = true) }?.let { meta to it }
            }
            if (matchedTargets.isNotEmpty()) {
                addUnique("用户主目录 (${user.name})", user.path, "home")
                for ((meta, match) in matchedTargets) {
                    addUnique(meta.first, match.path, meta.second)
                }
                matchedUser = true
                break
            } else if (fallbackUser == null) {
                fallbackUser = user.name to user.path
            }
        }
        if (!matchedUser && fallbackUser != null) {
            val (userName, userPath) = fallbackUser
            addUnique("用户主目录 ($userName)", userPath, "home")
        }
    }

    if (roots.any { it == "/" }) {
        val homeUsers = listEntries("/home").filter { it.isDir && !it.name.startsWith(".") && it.name != "lost+found" }
        val targetDirs = listOf(
            "Downloads" to ("下载" to "downloads"),
            "Desktop" to ("桌面" to "desktop"),
            "Documents" to ("文档" to "documents"),
            "Pictures" to ("图片" to "pictures")
        )
        for (user in homeUsers.take(4)) {
            val subEntries = listEntries(user.path).filter { it.isDir }
            addUnique("用户主目录 (${user.name})", user.path, "home")
            for ((dirName, meta) in targetDirs) {
                val match = subEntries.firstOrNull { it.name.equals(dirName, ignoreCase = true) }
                if (match != null) {
                    addUnique(meta.first, match.path, meta.second)
                }
            }
            if (subEntries.isNotEmpty()) break
        }
        val tmpEntries = listEntries("/tmp")
        if (tmpEntries.isNotEmpty() || roots.any { it == "/" }) {
            addUnique("临时目录 (/tmp)", "/tmp", "tmp")
        }
    }

    val androidStorage = roots.firstOrNull { it == "/storage/emulated/0" }
    if (androidStorage != null) {
        val sub = listEntries(androidStorage).filter { it.isDir }
        listOf(
            "Download" to ("下载" to "downloads"),
            "DCIM" to ("相册 (DCIM)" to "pictures"),
            "Pictures" to ("图片" to "pictures"),
            "Documents" to ("文档" to "documents")
        ).forEach { (name, meta) ->
            val match = sub.firstOrNull { it.name.equals(name, ignoreCase = true) }
            if (match != null) {
                addUnique(meta.first, match.path, meta.second)
            }
        }
    }

    return shortcuts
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

private data class SavedDownloadResult(
    val displayLabel: String,
    val uri: Uri?,
    val mimeType: String
)

private fun saveFileToDownloads(context: Context, sourceFile: File, fileName: String): SavedDownloadResult {
    val safeName = fileName.replace('/', '_').replace('\\', '_').ifBlank { "download.bin" }
    val mimeType = inferMimeTypeFromFileName(safeName)
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
        val resolver = context.contentResolver
        val values = ContentValues().apply {
            put(MediaStore.MediaColumns.DISPLAY_NAME, safeName)
            put(MediaStore.MediaColumns.MIME_TYPE, mimeType)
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
                return SavedDownloadResult("Downloads/P2PRemote/", uri, mimeType)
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
    val fallbackUri = runCatching {
        FileProvider.getUriForFile(context, "${context.packageName}.fileprovider", dest)
    }.getOrNull()
    return SavedDownloadResult("Downloads/P2PRemote/", fallbackUri, mimeType)
}

private fun openSavedDownload(context: Context, uriString: String, mimeType: String) {
    runCatching {
        val uri = Uri.parse(uriString)
        val intent = Intent(Intent.ACTION_VIEW).apply {
            setDataAndType(uri, mimeType.ifBlank { "*/*" })
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        context.startActivity(Intent.createChooser(intent, "打开文件"))
    }
}

private fun shareSavedDownload(context: Context, uriString: String, mimeType: String, fileName: String) {
    runCatching {
        val uri = Uri.parse(uriString)
        val intent = Intent(Intent.ACTION_SEND).apply {
            type = mimeType.ifBlank { "*/*" }
            putExtra(Intent.EXTRA_STREAM, uri)
            putExtra(Intent.EXTRA_SUBJECT, fileName)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        context.startActivity(Intent.createChooser(intent, "分享 $fileName"))
    }
}

private fun saveImageBitmapToGallery(context: Context, bitmap: Bitmap, fileName: String): Result<String> = runCatching {
    val safeName = fileName.replace('/', '_').replace('\\', '_').ifBlank { "image_${System.currentTimeMillis()}.jpg" }
    val inferred = inferMimeTypeFromFileName(safeName)
    val mimeType = if (inferred.startsWith("image/")) inferred else "image/jpeg"
    val isPng = mimeType == "image/png"
    val compressFormat = if (isPng) Bitmap.CompressFormat.PNG else Bitmap.CompressFormat.JPEG
    val finalName = if (safeName.contains('.')) safeName else "$safeName.jpg"

    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
        val resolver = context.contentResolver
        val values = ContentValues().apply {
            put(MediaStore.MediaColumns.DISPLAY_NAME, finalName)
            put(MediaStore.MediaColumns.MIME_TYPE, mimeType)
            put(MediaStore.MediaColumns.RELATIVE_PATH, Environment.DIRECTORY_PICTURES + "/P2PRemote")
            put(MediaStore.MediaColumns.IS_PENDING, 1)
        }
        val uri = resolver.insert(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, values)
            ?: error("无法创建相册条目")
        val ok = runCatching {
            resolver.openOutputStream(uri)?.use { out ->
                if (!bitmap.compress(compressFormat, 95, out)) {
                    error("图片编码失败")
                }
            } ?: error("无法打开相册输出流")
            values.clear()
            values.put(MediaStore.MediaColumns.IS_PENDING, 0)
            resolver.update(uri, values, null, null)
        }
        if (ok.isSuccess) {
            return@runCatching "Pictures/P2PRemote/$finalName"
        }
        runCatching { resolver.delete(uri, null, null) }
        throw ok.exceptionOrNull() ?: IOException("保存相册失败")
    }
    val dir = File(
        context.getExternalFilesDir(Environment.DIRECTORY_PICTURES) ?: context.filesDir,
        "P2PRemote"
    ).apply { mkdirs() }
    val dest = File(dir, finalName)
    dest.outputStream().use { out ->
        if (!bitmap.compress(compressFormat, 95, out)) {
            error("图片编码失败")
        }
    }
    "Pictures/P2PRemote/$finalName"
}

private fun shareImageBitmapViaFileProvider(
    context: Context,
    bitmap: Bitmap,
    fileName: String,
    onNotify: (String, Boolean) -> Unit
) {
    runCatching {
        val previewDir = PreviewCacheManager.previewDir(context).apply { mkdirs() }
        val cleanBase = fileName.replace(Regex("[^A-Za-z0-9._-]"), "_").ifBlank { "shared_image.jpg" }
        val isPng = cleanBase.endsWith(".png", ignoreCase = true)
        val outFile = File(previewDir, "share_${System.currentTimeMillis()}_$cleanBase")
        outFile.outputStream().use { out ->
            bitmap.compress(if (isPng) Bitmap.CompressFormat.PNG else Bitmap.CompressFormat.JPEG, 95, out)
        }
        val uri = FileProvider.getUriForFile(context, "${context.packageName}.fileprovider", outFile)
        val mimeType = inferMimeTypeFromFileName(cleanBase).takeIf { it.startsWith("image/") } ?: "image/jpeg"
        val intent = Intent(Intent.ACTION_SEND).apply {
            type = mimeType
            putExtra(Intent.EXTRA_STREAM, uri)
            putExtra(Intent.EXTRA_SUBJECT, fileName)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        context.startActivity(Intent.createChooser(intent, "分享图片"))
    }.onFailure { err ->
        onNotify("分享失败：${err.message ?: "未找到可用应用"}", true)
    }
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

private data class FileBadgeStyle(
    val icon: ImageVector,
    val fg: Color,
    val bg: Color
)

@Composable
private fun fileBadgeStyle(isDir: Boolean, previewKind: String): FileBadgeStyle = when {
    isDir -> FileBadgeStyle(Icons.Rounded.Folder, D1Amber, D1AmberSoft)
    previewKind == "video" -> FileBadgeStyle(Icons.Rounded.Movie, D1Cobalt, D1CobaltSoft)
    previewKind == "image" -> FileBadgeStyle(Icons.Rounded.Image, D1Green, D1GreenSoft)
    previewKind == "audio" -> FileBadgeStyle(Icons.Rounded.MusicNote, D1Violet, D1VioletSoft)
    previewKind == "pdf" -> FileBadgeStyle(Icons.Rounded.PictureAsPdf, D1Danger, D1DangerSoft)
    previewKind == "docx" -> FileBadgeStyle(Icons.Rounded.Description, D1Cobalt, D1CobaltSoft)
    previewKind == "xlsx" -> FileBadgeStyle(Icons.Rounded.TableChart, D1Green, D1GreenSoft)
    previewKind == "text" -> FileBadgeStyle(Icons.Rounded.Description, D1Slate, D1SlateSoft)
    else -> FileBadgeStyle(Icons.Rounded.InsertDriveFile, D1InkSecondary, D1Canvas)
}

private fun classifyAndroidPreviewKind(name: String): String = classifyMediaAndDocPreviewKind(name)

private fun encodeUrlQueryValue(value: String): String {
    return URLEncoder.encode(value, "UTF-8").replace("+", "%20")
}

private fun resolveMediaStreamUrl(
    activeChannel: String,
    status: P2pStatus,
    controllerUrl: String,
    masterToken: String,
    hostId: String,
    remotePath: String,
    allowFileProxy: Boolean = true
): String? {
    if (hostId.isBlank() || remotePath.isBlank()) return null
    val localApiUrl = status.localApiUrl?.trim()?.trimEnd('/')
    if (activeChannel == "direct" && !localApiUrl.isNullOrBlank()) {
        return "$localApiUrl/local-api/fs/download" +
            "?peer=${encodeUrlQueryValue(hostId)}" +
            "&path=${encodeUrlQueryValue(remotePath)}" +
            "&token=${encodeUrlQueryValue(masterToken.trim())}" +
            "&inline=1"
    }
    if (allowFileProxy && controllerUrl.isNotBlank() && masterToken.isNotBlank()) {
        return ControllerClient.buildProxyDownloadUrl(
            controllerUrl = controllerUrl,
            token = masterToken,
            deviceId = hostId,
            remotePath = remotePath,
            inline = true
        )
    }
    return null
}

private fun resolveFallbackStreamUrl(
    primaryStreamUrl: String?,
    controllerUrl: String,
    masterToken: String,
    hostId: String,
    remotePath: String,
    allowFileProxy: Boolean
): String? {
    if (!allowFileProxy || hostId.isBlank() || remotePath.isBlank()) return null
    if (controllerUrl.isBlank() || masterToken.isBlank()) return null
    val proxyUrl = ControllerClient.buildProxyDownloadUrl(
        controllerUrl = controllerUrl,
        token = masterToken,
        deviceId = hostId,
        remotePath = remotePath,
        inline = true
    )
    return proxyUrl.takeIf { it != primaryStreamUrl }
}

private fun resolveThumbnailUrls(
    activeChannel: String,
    status: P2pStatus,
    controllerUrl: String,
    masterToken: String,
    hostId: String,
    entry: FileEntry,
    allowFileProxy: Boolean,
    maxDim: Int = 160
): Pair<String?, String?> {
    if (entry.isDir || hostId.isBlank() || entry.path.isBlank()) return null to null
    val versionKey = "${entry.size}-${entry.modifiedUnix}"
    val directUrl = if (activeChannel == "direct") {
        ControllerClient.localApiThumbUrl(
            localApiUrl = status.localApiUrl,
            peerId = hostId,
            remotePath = entry.path,
            token = masterToken,
            maxDim = maxDim,
            versionKey = versionKey
        )
    } else {
        null
    }
    val proxyUrl = if (allowFileProxy) {
        ControllerClient.proxyFsThumbUrl(
            controllerUrl = controllerUrl,
            token = masterToken,
            deviceId = hostId,
            remotePath = entry.path,
            maxDim = maxDim,
            versionKey = versionKey
        )
    } else {
        null
    }
    return when (activeChannel) {
        "direct" -> {
            if (directUrl != null) {
                directUrl to proxyUrl?.takeIf { it != directUrl }
            } else {
                proxyUrl to null
            }
        }
        "proxy" -> proxyUrl to null
        else -> null to null
    }
}

private object PreviewBitmapCache {
    private val cache = object : android.util.LruCache<String, Bitmap>(16 * 1024 * 1024) {
        override fun sizeOf(key: String, value: Bitmap): Int = value.byteCount
    }

    fun get(key: String): Bitmap? = cache.get(key)
    fun put(key: String, bitmap: Bitmap) {
        if (bitmap.byteCount in 1..(12 * 1024 * 1024)) {
            cache.put(key, bitmap)
        }
    }
}

private fun computeInSampleSize(width: Int, height: Int, maxDim: Int): Int {
    var sample = 1
    var w = width
    var h = height
    while (w > maxDim || h > maxDim) {
        w /= 2
        h /= 2
        sample *= 2
    }
    return sample.coerceAtLeast(1)
}

private fun decodeSampledBitmap(bytes: ByteArray, maxDim: Int = 2048): Bitmap? {
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
    if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null
    val opts = BitmapFactory.Options().apply {
        inSampleSize = computeInSampleSize(bounds.outWidth, bounds.outHeight, maxDim)
        inPreferredConfig = Bitmap.Config.ARGB_8888
    }
    return BitmapFactory.decodeByteArray(bytes, 0, bytes.size, opts)
}

private fun decodeSampledBitmapFromFile(file: File, maxDim: Int = 2048): Bitmap? {
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeFile(file.absolutePath, bounds)
    if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null
    val opts = BitmapFactory.Options().apply {
        inSampleSize = computeInSampleSize(bounds.outWidth, bounds.outHeight, maxDim)
        inPreferredConfig = Bitmap.Config.ARGB_8888
    }
    return BitmapFactory.decodeFile(file.absolutePath, opts)
}

private fun fetchBoundedHttpBytes(
    urlStr: String,
    authToken: String,
    maxBytes: Int,
    useRangeHeader: Boolean
): Pair<ByteArray, Boolean> {
    val conn = (URL(urlStr).openConnection() as HttpURLConnection).apply {
        requestMethod = "GET"
        connectTimeout = 8_000
        readTimeout = 30_000
        useCaches = false
        if (authToken.isNotBlank()) {
            setRequestProperty("Authorization", "Bearer ${authToken.trim()}")
        }
        if (useRangeHeader) {
            setRequestProperty("Range", "bytes=0-${maxBytes - 1}")
        }
    }
    try {
        val code = conn.responseCode
        if (code !in 200..299) {
            error("HTTP $code")
        }
        val contentRange = conn.getHeaderField("Content-Range").orEmpty()
        val totalFromRange = contentRange.substringAfter('/', "").toLongOrNull() ?: -1L
        val contentLen = conn.contentLengthLong
        val out = ByteArrayOutputStream()
        val buf = ByteArray(16 * 1024)
        var totalRead = 0
        var hitCap = false
        conn.inputStream.use { input ->
            while (true) {
                val remaining = (maxBytes + 1) - totalRead
                if (remaining <= 0) {
                    hitCap = true
                    break
                }
                val read = input.read(buf, 0, minOf(buf.size, remaining))
                if (read <= 0) break
                val toWrite = minOf(read, maxBytes - totalRead)
                if (toWrite > 0) {
                    out.write(buf, 0, toWrite)
                    totalRead += toWrite
                }
                if (read > toWrite) {
                    hitCap = true
                    break
                }
            }
        }
        val truncated = hitCap ||
            (totalFromRange > maxBytes.toLong()) ||
            (contentLen > maxBytes.toLong())
        return out.toByteArray() to truncated
    } finally {
        conn.disconnect()
    }
}

@Composable
private fun FilePreviewDialog(
    entry: FileEntry,
    siblingEntries: List<FileEntry>,
    previewKind: String,
    streamUrl: String?,
    fallbackStreamUrl: String?,
    channelLabel: String,
    authToken: String,
    activeChannel: String,
    hostId: String,
    status: P2pStatus,
    controllerUrl: String,
    allowFileProxy: Boolean,
    bindStore: BindStore,
    onSelectEntry: (FileEntry) -> Unit,
    onDownload: () -> Unit,
    onDismiss: () -> Unit,
    onNotify: (String, Boolean) -> Unit
) {
    val context = LocalContext.current
    val badge = fileBadgeStyle(isDir = false, previewKind = previewKind)
    val isDarkStage = previewKind == "video" || previewKind == "image"
    var videoFullscreenMode by remember { mutableStateOf("none") }
    var imageFullscreen by remember { mutableStateOf(false) }
    val isVideoFullscreen = previewKind == "video" && videoFullscreenMode != "none"
    val isImageFullscreen = previewKind == "image" && imageFullscreen
    val isFullscreen = isVideoFullscreen || isImageFullscreen

    val previewableSiblings = remember(siblingEntries) {
        siblingEntries.filter { !it.isDir && classifyAndroidPreviewKind(it.name) != "none" }
    }
    val imageSiblings = remember(siblingEntries, entry) {
        val list = siblingEntries.filter { !it.isDir && classifyAndroidPreviewKind(it.name) == "image" }
        if (previewKind == "image" && list.none { it.path == entry.path }) list + entry else list
    }
    val videoSiblings = remember(siblingEntries, entry) {
        val list = siblingEntries.filter { !it.isDir && classifyAndroidPreviewKind(it.name) == "video" }
        if (previewKind == "video" && list.none { it.path == entry.path }) list + entry else list
    }
    val currentPreviewIdx = remember(previewableSiblings, entry.path) {
        previewableSiblings.indexOfFirst { it.path == entry.path }
    }
    val currentVideoIdx = remember(videoSiblings, entry.path) {
        videoSiblings.indexOfFirst { it.path == entry.path }
    }

    Dialog(
        onDismissRequest = {
            when {
                isVideoFullscreen -> videoFullscreenMode = "none"
                isImageFullscreen -> imageFullscreen = false
                else -> onDismiss()
            }
        },
        properties = DialogProperties(
            usePlatformDefaultWidth = false,
            decorFitsSystemWindows = !isFullscreen
        )
    ) {
        val dialogView = LocalView.current
        val dialogWin = remember(dialogView) { (dialogView.parent as? androidx.compose.ui.window.DialogWindowProvider)?.window }
        val activityWin = remember(context) { (context as? Activity)?.window }
        LaunchedEffect(isFullscreen, dialogWin) {
            val win = dialogWin ?: return@LaunchedEffect
            configurePreviewDialogWindow(win, isFullscreen)
        }
        LaunchedEffect(isImageFullscreen, activityWin, dialogWin) {
            if (previewKind == "image") {
                setSystemBarsHidden(activityWin, dialogWin, isImageFullscreen)
            }
        }
        DisposableEffect(activityWin, dialogWin) {
            onDispose {
                if (imageFullscreen) {
                    setSystemBarsHidden(activityWin, dialogWin, false)
                }
            }
        }
        Surface(
            modifier = if (isFullscreen) {
                Modifier.fillMaxSize()
            } else {
                Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 12.dp, vertical = 20.dp)
            },
            shape = if (isFullscreen) RoundedCornerShape(0.dp) else RoundedCornerShape(20.dp),
            color = if (isDarkStage || isFullscreen) Color(0xFF0F172A) else D1Card,
            tonalElevation = 0.dp,
            shadowElevation = if (isFullscreen) 0.dp else 12.dp
        ) {
            Column(modifier = if (isFullscreen) Modifier.fillMaxSize() else Modifier.fillMaxWidth()) {
                if (!isFullscreen) {
                    // Header
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .background(D1Card)
                            .padding(start = 14.dp, end = 6.dp, top = 10.dp, bottom = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        Surface(
                            shape = RoundedCornerShape(9.dp),
                            color = badge.bg,
                            modifier = Modifier.size(34.dp)
                        ) {
                            Box(contentAlignment = Alignment.Center) {
                                Icon(
                                    imageVector = badge.icon,
                                    contentDescription = null,
                                    tint = badge.fg,
                                    modifier = Modifier.size(18.dp)
                                )
                            }
                        }
                        Column(modifier = Modifier.weight(1f)) {
                            Text(
                                text = entry.name,
                                fontSize = 14.sp,
                                fontWeight = FontWeight.SemiBold,
                                color = D1InkPrimary,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis
                            )
                            Text(
                                text = "${formatBytes(entry.size)} · $channelLabel",
                                fontSize = 11.sp,
                                color = D1InkMuted,
                                style = TnumStyle,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis
                            )
                        }
                        if (previewableSiblings.size > 1 && currentPreviewIdx >= 0) {
                            IconButton(
                                onClick = {
                                    if (currentPreviewIdx > 0) {
                                        onSelectEntry(previewableSiblings[currentPreviewIdx - 1])
                                    }
                                },
                                enabled = currentPreviewIdx > 0,
                                modifier = Modifier.size(34.dp)
                            ) {
                                Icon(
                                    imageVector = Icons.Rounded.ChevronLeft,
                                    contentDescription = "上一个",
                                    tint = if (currentPreviewIdx > 0) D1InkPrimary else D1Border
                                )
                            }
                            IconButton(
                                onClick = {
                                    if (currentPreviewIdx < previewableSiblings.lastIndex) {
                                        onSelectEntry(previewableSiblings[currentPreviewIdx + 1])
                                    }
                                },
                                enabled = currentPreviewIdx < previewableSiblings.lastIndex,
                                modifier = Modifier.size(34.dp)
                            ) {
                                Icon(
                                    imageVector = Icons.Rounded.ChevronRight,
                                    contentDescription = "下一个",
                                    tint = if (currentPreviewIdx < previewableSiblings.lastIndex) D1InkPrimary else D1Border
                                )
                            }
                        }
                        IconButton(onClick = onDownload, modifier = Modifier.size(36.dp)) {
                            Icon(
                                imageVector = Icons.Rounded.Download,
                                contentDescription = "下载",
                                tint = D1Cobalt
                            )
                        }
                        IconButton(onClick = onDismiss, modifier = Modifier.size(36.dp)) {
                            Icon(
                                imageVector = Icons.Rounded.Close,
                                contentDescription = "关闭",
                                tint = D1InkSecondary
                            )
                        }
                    }
                    HorizontalDivider(color = D1Border, thickness = 0.5.dp)
                }

                // Body by preview kind
                when (previewKind) {
                    "video" -> {
                        val resumeKey = remember(hostId, entry.path, entry.size, entry.modifiedUnix) {
                            buildVideoResumeKey(hostId, entry.path, entry.size, entry.modifiedUnix)
                        }
                        ExoVideoPreviewPlayer(
                            streamUrl = streamUrl,
                            authToken = authToken,
                            isAudioOnly = false,
                            fileName = entry.name,
                            fullscreenMode = videoFullscreenMode,
                            onFullscreenModeChange = { videoFullscreenMode = it },
                            onDownload = onDownload,
                            onNotify = onNotify,
                            onClose = onDismiss,
                            fallbackStreamUrl = fallbackStreamUrl,
                            resumeKey = resumeKey,
                            loadResumePositionMs = { key -> bindStore.loadVideoResumePositionMs(key) },
                            saveResumePositionMs = { key, posMs -> bindStore.saveVideoResumePositionMs(key, posMs) },
                            clearResumePosition = { key -> bindStore.clearVideoResumePosition(key) },
                            onPrevVideo = if (videoSiblings.size > 1 && currentVideoIdx > 0) {
                                { onSelectEntry(videoSiblings[currentVideoIdx - 1]) }
                            } else {
                                null
                            },
                            onNextVideo = if (videoSiblings.size > 1 && currentVideoIdx >= 0 && currentVideoIdx < videoSiblings.lastIndex) {
                                { onSelectEntry(videoSiblings[currentVideoIdx + 1]) }
                            } else {
                                null
                            },
                            videoIndexLabel = if (videoSiblings.size > 1 && currentVideoIdx >= 0) {
                                "${currentVideoIdx + 1} / ${videoSiblings.size}"
                            } else {
                                null
                            }
                        )
                    }
                    "audio" -> ExoAudioPreviewPlayer(
                        fileName = entry.name,
                        streamUrl = streamUrl,
                        authToken = authToken,
                        onDownload = onDownload,
                        onNotify = onNotify,
                        fallbackStreamUrl = fallbackStreamUrl
                    )
                    "pdf" -> PdfDocumentPreview(
                        entry = entry,
                        streamUrl = streamUrl,
                        authToken = authToken,
                        activeChannel = activeChannel,
                        hostId = hostId,
                        onDownload = onDownload,
                        onNotify = onNotify,
                        fallbackStreamUrl = fallbackStreamUrl
                    )
                    "docx", "xlsx" -> OfficeDocumentPreview(
                        entry = entry,
                        kind = previewKind,
                        streamUrl = streamUrl,
                        authToken = authToken,
                        activeChannel = activeChannel,
                        hostId = hostId,
                        onDownload = onDownload,
                        onNotify = onNotify,
                        fallbackStreamUrl = fallbackStreamUrl
                    )
                    "image" -> ImagePreviewBody(
                        entry = entry,
                        galleryImages = imageSiblings,
                        authToken = authToken,
                        activeChannel = activeChannel,
                        hostId = hostId,
                        status = status,
                        controllerUrl = controllerUrl,
                        allowFileProxy = allowFileProxy,
                        isFullscreen = isImageFullscreen,
                        onToggleFullscreen = { imageFullscreen = !imageFullscreen },
                        onSelectImageEntry = onSelectEntry,
                        onDownload = onDownload,
                        onNotify = onNotify,
                        onClose = onDismiss
                    )
                    else -> SelectableTextPreview(
                        entry = entry,
                        streamUrl = streamUrl,
                        authToken = authToken,
                        activeChannel = activeChannel,
                        hostId = hostId,
                        onDownload = onDownload,
                        onNotify = onNotify,
                        fallbackStreamUrl = fallbackStreamUrl
                    )
                }
            }
        }
    }
}

private suspend fun loadPreviewImageBitmap(
    context: Context,
    entry: FileEntry,
    hostId: String,
    activeChannel: String,
    status: P2pStatus,
    controllerUrl: String,
    authToken: String,
    allowFileProxy: Boolean
): Result<Bitmap> {
    val cacheKey = "$hostId|${entry.path}|${entry.modifiedUnix}"
    PreviewBitmapCache.get(cacheKey)?.let { return Result.success(it) }
    val streamUrl = resolveMediaStreamUrl(
        activeChannel = activeChannel,
        status = status,
        controllerUrl = controllerUrl,
        masterToken = authToken,
        hostId = hostId,
        remotePath = entry.path,
        allowFileProxy = allowFileProxy
    )
    val fallbackStreamUrl = resolveFallbackStreamUrl(
        primaryStreamUrl = streamUrl,
        controllerUrl = controllerUrl,
        masterToken = authToken,
        hostId = hostId,
        remotePath = entry.path,
        allowFileProxy = allowFileProxy
    )
    val inMemoryLimitBytes = 12 * 1024 * 1024
    if (entry.size > 32L * 1024L * 1024L) {
        return Result.failure(IllegalStateException("图片体积超过 32 MB，请下载后查看"))
    }
    val httpCandidates = listOfNotNull(
        streamUrl?.takeIf { it.isNotBlank() },
        fallbackStreamUrl?.takeIf { it.isNotBlank() }
    ).distinct()
    if (entry.size <= inMemoryLimitBytes.toLong() && httpCandidates.isNotEmpty()) {
        for (candidateUrl in httpCandidates) {
            val memResult = runCatching {
                val (bytes, truncated) = fetchBoundedHttpBytes(
                    urlStr = candidateUrl,
                    authToken = authToken,
                    maxBytes = inMemoryLimitBytes,
                    useRangeHeader = false
                )
                if (truncated) {
                    null
                } else if (bytes.isEmpty()) {
                    error("图片内容为空")
                } else {
                    val bmp = decodeSampledBitmap(bytes, 2048) ?: error("无法解码图片")
                    PreviewBitmapCache.put(cacheKey, bmp)
                    bmp
                }
            }
            val decoded = memResult.getOrNull()
            if (decoded != null) {
                return Result.success(decoded)
            }
        }
    }
    val fileRes = downloadFileForPreview(
        context = context,
        entry = entry,
        streamUrl = streamUrl,
        authToken = authToken,
        activeChannel = activeChannel,
        hostId = hostId,
        onProgress = { _, _ -> },
        fallbackStreamUrl = fallbackStreamUrl
    )
    return fileRes.mapCatching { file ->
        try {
            val bmp = decodeSampledBitmapFromFile(file, 2048) ?: error("无法解码图片")
            PreviewBitmapCache.put(cacheKey, bmp)
            bmp
        } finally {
            PreviewCacheManager.deleteFileQuietly(file)
        }
    }
}

@Composable
private fun ImagePreviewBody(
    entry: FileEntry,
    galleryImages: List<FileEntry>,
    authToken: String,
    activeChannel: String,
    hostId: String,
    status: P2pStatus,
    controllerUrl: String,
    allowFileProxy: Boolean,
    isFullscreen: Boolean,
    onToggleFullscreen: () -> Unit,
    onSelectImageEntry: (FileEntry) -> Unit,
    onDownload: () -> Unit,
    onNotify: (String, Boolean) -> Unit,
    onClose: () -> Unit
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val images = remember(galleryImages, entry) {
        if (galleryImages.isNotEmpty()) galleryImages else listOf(entry)
    }
    val initialPage = remember(images, entry.path) {
        images.indexOfFirst { it.path == entry.path }.coerceAtLeast(0)
    }
    val pagerState = rememberPagerState(initialPage = initialPage, pageCount = { images.size })
    var activeScale by remember { mutableFloatStateOf(1f) }
    var showOverlayChrome by remember(isFullscreen) { mutableStateOf(true) }
    var isSavingGallery by remember { mutableStateOf(false) }

    // Keep pager aligned if header Prev/Next changed entry externally
    LaunchedEffect(entry.path, images) {
        val targetIdx = images.indexOfFirst { it.path == entry.path }
        if (targetIdx >= 0 && targetIdx != pagerState.currentPage) {
            activeScale = 1f
            pagerState.scrollToPage(targetIdx)
        }
    }

    // Sync swipe page changes back to dialog entry state + smoothly preload adjacent images
    LaunchedEffect(pagerState.currentPage, images) {
        activeScale = 1f
        val current = images.getOrNull(pagerState.currentPage) ?: return@LaunchedEffect
        if (current.path != entry.path) {
            onSelectImageEntry(current)
        }
        val neighbors = listOfNotNull(
            images.getOrNull(pagerState.currentPage - 1),
            images.getOrNull(pagerState.currentPage + 1)
        )
        neighbors.forEach { neighbor ->
            launch(Dispatchers.IO) {
                runCatching {
                    loadPreviewImageBitmap(
                        context = context,
                        entry = neighbor,
                        hostId = hostId,
                        activeChannel = activeChannel,
                        status = status,
                        controllerUrl = controllerUrl,
                        authToken = authToken,
                        allowFileProxy = allowFileProxy
                    )
                }
            }
        }
    }

    val currentImage = images.getOrNull(pagerState.currentPage) ?: entry
    val currentCacheKey = "$hostId|${currentImage.path}|${currentImage.modifiedUnix}"

    Box(
        modifier = (if (isFullscreen) {
            Modifier.fillMaxSize()
        } else {
            Modifier
                .fillMaxWidth()
                .heightIn(min = 320.dp, max = 540.dp)
        }).background(Color(0xFF090D16)),
        contentAlignment = Alignment.Center
    ) {
        HorizontalPager(
            state = pagerState,
            userScrollEnabled = activeScale <= 1.05f,
            modifier = Modifier.fillMaxSize()
        ) { page ->
            val pageEntry = images[page]
            val pageKey = "$hostId|${pageEntry.path}|${pageEntry.modifiedUnix}"
            var bitmap by remember(pageKey) { mutableStateOf(PreviewBitmapCache.get(pageKey)) }
            var isLoading by remember(pageKey) { mutableStateOf(bitmap == null) }
            var loadError by remember(pageKey) { mutableStateOf<String?>(null) }
            var scale by remember(pageKey) { mutableFloatStateOf(1f) }
            var offset by remember(pageKey) { mutableStateOf(Offset.Zero) }
            var containerSize by remember { mutableStateOf(IntSize.Zero) }

            // Reset zoom when leaving this page
            LaunchedEffect(pagerState.currentPage) {
                if (pagerState.currentPage != page) {
                    scale = 1f
                    offset = Offset.Zero
                } else {
                    activeScale = scale
                }
            }

            LaunchedEffect(pageKey, activeChannel, controllerUrl) {
                val memHit = PreviewBitmapCache.get(pageKey)
                if (memHit != null) {
                    bitmap = memHit
                    isLoading = false
                    loadError = null
                    return@LaunchedEffect
                }
                isLoading = true
                loadError = null
                val loaded = withContext(Dispatchers.IO) {
                    loadPreviewImageBitmap(
                        context = context,
                        entry = pageEntry,
                        hostId = hostId,
                        activeChannel = activeChannel,
                        status = status,
                        controllerUrl = controllerUrl,
                        authToken = authToken,
                        allowFileProxy = allowFileProxy
                    )
                }
                loaded.onSuccess { bmp ->
                    bitmap = bmp
                }.onFailure { err ->
                    loadError = err.message ?: "加载图片失败"
                }
                isLoading = false
            }

            fun clampOffset(raw: Offset, s: Float): Offset {
                if (s <= 1f || containerSize.width <= 0 || containerSize.height <= 0) return Offset.Zero
                val maxX = ((containerSize.width * (s - 1f)) / 2f).coerceAtLeast(0f)
                val maxY = ((containerSize.height * (s - 1f)) / 2f).coerceAtLeast(0f)
                return Offset(
                    x = raw.x.coerceIn(-maxX, maxX),
                    y = raw.y.coerceIn(-maxY, maxY)
                )
            }

            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .onSizeChanged { containerSize = it }
                    .pointerInput(pageKey) {
                        detectTapGestures(
                            onTap = {
                                if (isFullscreen) {
                                    showOverlayChrome = !showOverlayChrome
                                }
                            },
                            onDoubleTap = { tapOffset ->
                                if (scale > 1.05f) {
                                    scale = 1f
                                    offset = Offset.Zero
                                } else {
                                    val targetScale = 2.5f
                                    val centerX = containerSize.width / 2f
                                    val centerY = containerSize.height / 2f
                                    val desired = Offset(
                                        x = (centerX - tapOffset.x) * (targetScale - 1f),
                                        y = (centerY - tapOffset.y) * (targetScale - 1f)
                                    )
                                    scale = targetScale
                                    offset = clampOffset(desired, targetScale)
                                }
                                if (pagerState.currentPage == page) {
                                    activeScale = scale
                                }
                            }
                        )
                    }
                    .pointerInput(pageKey) {
                        awaitEachGesture {
                            awaitFirstDown(requireUnconsumed = false)
                            do {
                                val event = awaitPointerEvent()
                                val pressedCount = event.changes.count { it.pressed }
                                if (pressedCount >= 2) {
                                    val zoomChange = event.calculateZoom()
                                    val panChange = event.calculatePan()
                                    val nextScale = (scale * zoomChange).coerceIn(1f, 5f)
                                    val nextOffset = if (nextScale <= 1.02f) {
                                        Offset.Zero
                                    } else {
                                        clampOffset(offset + panChange, nextScale)
                                    }
                                    scale = nextScale
                                    offset = nextOffset
                                    if (pagerState.currentPage == page) {
                                        activeScale = nextScale
                                    }
                                    event.changes.forEach { it.consume() }
                                } else if (pressedCount == 1 && scale > 1.05f) {
                                    val panChange = event.calculatePan()
                                    if (panChange != Offset.Zero) {
                                        offset = clampOffset(offset + panChange, scale)
                                        event.changes.forEach { it.consume() }
                                    }
                                }
                            } while (event.changes.any { it.pressed })
                        }
                    },
                contentAlignment = Alignment.Center
            ) {
                when {
                    isLoading -> {
                        Column(
                            horizontalAlignment = Alignment.CenterHorizontally,
                            verticalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            CircularProgressIndicator(
                                modifier = Modifier.size(28.dp),
                                strokeWidth = 2.5.dp,
                                color = D1Cobalt
                            )
                            Text("正在加载图片…", fontSize = 12.sp, color = D1Border)
                        }
                    }
                    loadError != null -> {
                        Column(
                            modifier = Modifier.padding(24.dp),
                            horizontalAlignment = Alignment.CenterHorizontally,
                            verticalArrangement = Arrangement.spacedBy(10.dp)
                        ) {
                            Icon(Icons.Rounded.WarningAmber, contentDescription = null, tint = D1Amber, modifier = Modifier.size(30.dp))
                            Text(
                                text = loadError.orEmpty(),
                                fontSize = 12.sp,
                                color = Color.White,
                                textAlign = TextAlign.Center
                            )
                            Button(
                                onClick = onDownload,
                                colors = ButtonDefaults.buttonColors(containerColor = D1Cobalt),
                                shape = RoundedCornerShape(10.dp)
                            ) {
                                Text("下载到本地", fontSize = 12.sp)
                            }
                        }
                    }
                    bitmap != null -> {
                        val bmp = bitmap ?: return@Box
                        val imageBitmap = remember(bmp) { bmp.asImageBitmap() }
                        Image(
                            bitmap = imageBitmap,
                            contentDescription = pageEntry.name,
                            contentScale = ContentScale.Fit,
                            modifier = Modifier
                                .fillMaxSize()
                                .graphicsLayer {
                                    scaleX = scale
                                    scaleY = scale
                                    translationX = offset.x
                                    translationY = offset.y
                                }
                        )
                    }
                }
            }
        }

        // Top fullscreen bar (filename + counter + close/exit)
        AnimatedVisibility(
            visible = isFullscreen && showOverlayChrome,
            enter = fadeIn(),
            exit = fadeOut(),
            modifier = Modifier
                .align(Alignment.TopCenter)
                .fillMaxWidth()
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(
                        Brush.verticalGradient(listOf(Color(0xCC000000), Color(0x00000000)))
                    )
                    .displayCutoutPadding()
                    .padding(horizontal = 14.dp, vertical = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                Text(
                    text = currentImage.name,
                    color = Color.White,
                    fontSize = 13.sp,
                    fontWeight = FontWeight.Medium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f)
                )
                if (images.size > 1) {
                    Surface(shape = RoundedCornerShape(999.dp), color = Color(0x55FFFFFF)) {
                        Text(
                            text = "${pagerState.currentPage + 1} / ${images.size}",
                            color = Color.White,
                            fontSize = 11.sp,
                            fontWeight = FontWeight.SemiBold,
                            style = TnumStyle,
                            modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp)
                        )
                    }
                }
                IconButton(onClick = onToggleFullscreen, modifier = Modifier.size(34.dp)) {
                    Icon(
                        imageVector = Icons.Rounded.FullscreenExit,
                        contentDescription = "退出全屏",
                        tint = Color.White
                    )
                }
                IconButton(onClick = onClose, modifier = Modifier.size(34.dp)) {
                    Icon(
                        imageVector = Icons.Rounded.Close,
                        contentDescription = "关闭",
                        tint = Color.White
                    )
                }
            }
        }

        // Index pill in non-fullscreen mode when multiple images exist
        if (!isFullscreen && images.size > 1) {
            Surface(
                shape = RoundedCornerShape(999.dp),
                color = Color(0xB30F172A),
                modifier = Modifier
                    .align(Alignment.TopEnd)
                    .padding(10.dp)
            ) {
                Text(
                    text = "${pagerState.currentPage + 1} / ${images.size}",
                    fontSize = 11.sp,
                    fontWeight = FontWeight.SemiBold,
                    color = Color.White,
                    style = TnumStyle,
                    modifier = Modifier.padding(horizontal = 9.dp, vertical = 4.dp)
                )
            }
        }

        // Bottom gallery action dock: Save to Gallery + Share + Fullscreen Toggle
        AnimatedVisibility(
            visible = !isFullscreen || showOverlayChrome,
            enter = fadeIn(),
            exit = fadeOut(),
            modifier = Modifier
                .align(Alignment.BottomCenter)
                .fillMaxWidth()
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(
                        Brush.verticalGradient(listOf(Color(0x00000000), Color(0xCC000000)))
                    )
                    .then(if (isFullscreen) Modifier.displayCutoutPadding() else Modifier)
                    .padding(horizontal = 12.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                Surface(
                    shape = RoundedCornerShape(999.dp),
                    color = Color(0xCC0F172A),
                    border = BorderStroke(0.75.dp, Color(0x44FFFFFF)),
                    modifier = Modifier.clickable(enabled = !isSavingGallery) {
                        val bmp = PreviewBitmapCache.get(currentCacheKey)
                        if (bmp == null) {
                            onNotify("图片尚未加载完成，请稍候", true)
                        } else {
                            isSavingGallery = true
                            scope.launch {
                                val res = withContext(Dispatchers.IO) {
                                    saveImageBitmapToGallery(context.applicationContext, bmp, currentImage.name)
                                }
                                isSavingGallery = false
                                res.onSuccess { savedPath ->
                                    onNotify("已保存到相册：$savedPath", false)
                                }.onFailure { err ->
                                    onNotify("保存到相册失败：${err.message ?: "未知错误"}", true)
                                }
                            }
                        }
                    }
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(4.dp)
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.SaveAlt,
                            contentDescription = "保存到相册",
                            tint = Color.White,
                            modifier = Modifier.size(15.dp)
                        )
                        Text(
                            text = if (isSavingGallery) "保存中…" else "保存到相册",
                            fontSize = 11.sp,
                            color = Color.White,
                            fontWeight = FontWeight.Medium
                        )
                    }
                }
                Surface(
                    shape = RoundedCornerShape(999.dp),
                    color = Color(0xCC0F172A),
                    border = BorderStroke(0.75.dp, Color(0x44FFFFFF)),
                    modifier = Modifier.clickable {
                        val bmp = PreviewBitmapCache.get(currentCacheKey)
                        if (bmp == null) {
                            onNotify("图片尚未加载完成，请稍候", true)
                        } else {
                            shareImageBitmapViaFileProvider(context, bmp, currentImage.name, onNotify)
                        }
                    }
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(4.dp)
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.Share,
                            contentDescription = "分享",
                            tint = Color.White,
                            modifier = Modifier.size(15.dp)
                        )
                        Text(
                            text = "分享",
                            fontSize = 11.sp,
                            color = Color.White,
                            fontWeight = FontWeight.Medium
                        )
                    }
                }
                Spacer(Modifier.weight(1f))
                Surface(
                    shape = RoundedCornerShape(999.dp),
                    color = Color(0xCC0F172A),
                    border = BorderStroke(0.75.dp, Color(0x44FFFFFF)),
                    modifier = Modifier.clickable(onClick = onToggleFullscreen)
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(4.dp)
                    ) {
                        Icon(
                            imageVector = if (isFullscreen) Icons.Rounded.FullscreenExit else Icons.Rounded.Fullscreen,
                            contentDescription = if (isFullscreen) "退出全屏" else "全屏查看",
                            tint = Color.White,
                            modifier = Modifier.size(16.dp)
                        )
                        Text(
                            text = if (isFullscreen) "退出全屏" else "全屏",
                            fontSize = 11.sp,
                            color = Color.White,
                            fontWeight = FontWeight.Medium
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun PlainConnectionDiagnosticsCard(
    hostName: String,
    phaseDetail: String,
    natType: String,
    isThirdPartyVpnActive: Boolean,
    isPunching: Boolean,
    isReconnecting: Boolean,
    allowFileProxy: Boolean,
    onRetryDirect: () -> Unit,
    onSwitchToProxyFiles: () -> Unit
) {
    val plainReason = remember(phaseDetail, natType, isThirdPartyVpnActive, isPunching) {
        UserFacingMessages.plainDirectBlockedReason(
            phaseDetail = phaseDetail,
            natType = natType,
            isThirdPartyVpnActive = isThirdPartyVpnActive,
            isPunching = isPunching
        )
    }
    D1SurfaceCard {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp)
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                Surface(
                    shape = CircleShape,
                    color = D1AmberSoft,
                    modifier = Modifier.size(28.dp)
                ) {
                    Box(contentAlignment = Alignment.Center) {
                        Icon(
                            imageVector = Icons.Rounded.WarningAmber,
                            contentDescription = null,
                            tint = D1Amber,
                            modifier = Modifier.size(16.dp)
                        )
                    }
                }
                Text(
                    text = "连接诊断 · 3 步定位",
                    fontSize = 14.sp,
                    fontWeight = FontWeight.Bold,
                    color = D1InkPrimary
                )
            }

            // Step 1
            Row(
                verticalAlignment = Alignment.Top,
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                Surface(
                    shape = CircleShape,
                    color = D1GreenSoft,
                    modifier = Modifier.size(20.dp)
                ) {
                    Box(contentAlignment = Alignment.Center) {
                        Text("1", fontSize = 11.sp, fontWeight = FontWeight.Bold, color = D1Green)
                    }
                }
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = "① 控制中心已连通",
                        fontSize = 12.sp,
                        fontWeight = FontWeight.SemiBold,
                        color = D1Green
                    )
                    Text(
                        text = "主机「$hostName」当前在线，控制信令正常。",
                        fontSize = 11.sp,
                        color = D1InkSecondary
                    )
                }
            }

            // Step 2
            Row(
                verticalAlignment = Alignment.Top,
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                Surface(
                    shape = CircleShape,
                    color = D1AmberSoft,
                    modifier = Modifier.size(20.dp)
                ) {
                    Box(contentAlignment = Alignment.Center) {
                        Text("2", fontSize = 11.sp, fontWeight = FontWeight.Bold, color = D1Amber)
                    }
                }
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = "② 点对点直连受阻",
                        fontSize = 12.sp,
                        fontWeight = FontWeight.SemiBold,
                        color = D1Amber
                    )
                    Text(
                        text = plainReason,
                        fontSize = 11.sp,
                        color = D1InkSecondary,
                        lineHeight = 16.sp
                    )
                }
            }

            // Step 3
            Row(
                verticalAlignment = Alignment.Top,
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                Surface(
                    shape = CircleShape,
                    color = D1CobaltSoft,
                    modifier = Modifier.size(20.dp)
                ) {
                    Box(contentAlignment = Alignment.Center) {
                        Text("3", fontSize = 11.sp, fontWeight = FontWeight.Bold, color = D1Cobalt)
                    }
                }
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = "③ 快速处理",
                        fontSize = 12.sp,
                        fontWeight = FontWeight.SemiBold,
                        color = D1Cobalt
                    )
                    Text(
                        text = "先点击下方重连直连，或切换应急文件通道先传文件；若仍不通可尝试切换 Wi-Fi / 手机流量。",
                        fontSize = 11.sp,
                        color = D1InkSecondary,
                        lineHeight = 16.sp
                    )
                }
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                OutlinedButton(
                    onClick = onRetryDirect,
                    enabled = !isReconnecting,
                    modifier = Modifier.weight(1f),
                    shape = RoundedCornerShape(10.dp),
                    border = BorderStroke(1.dp, D1Cobalt)
                ) {
                    if (isReconnecting) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(13.dp),
                            strokeWidth = 1.8.dp,
                            color = D1Cobalt
                        )
                        Spacer(Modifier.width(5.dp))
                    }
                    Text(
                        text = if (isReconnecting) "重连中…" else "立即重连",
                        fontSize = 12.sp,
                        color = D1Cobalt,
                        fontWeight = FontWeight.SemiBold
                    )
                }
                Button(
                    onClick = onSwitchToProxyFiles,
                    modifier = Modifier.weight(1.25f),
                    shape = RoundedCornerShape(10.dp),
                    colors = ButtonDefaults.buttonColors(containerColor = D1Amber)
                ) {
                    Text(
                        text = if (allowFileProxy) "切换应急文件通道" else "开启应急文件通道",
                        fontSize = 12.sp,
                        fontWeight = FontWeight.SemiBold,
                        maxLines = 1
                    )
                }
            }
        }
    }
}

@Composable
private fun ShareToDeviceDialog(
    uris: List<Uri>,
    hosts: List<DeviceItem>,
    defaultHostId: String,
    status: P2pStatus,
    controllerUrl: String,
    masterToken: String,
    networkConfig: NetworkConfig,
    bindStore: BindStore,
    onEnableFileProxy: (onDone: () -> Unit) -> Unit,
    onEnqueued: (targetHostId: String) -> Unit,
    onNotify: (String, Boolean) -> Unit,
    onDismiss: () -> Unit
) {
    val context = LocalContext.current
    val selectableHosts = remember(hosts) {
        val online = hosts.filter { it.online }
        if (online.isNotEmpty()) online else hosts
    }
    var selectedHostId by remember(selectableHosts, defaultHostId) {
        mutableStateOf(
            selectableHosts.firstOrNull { it.deviceId == defaultHostId }?.deviceId
                ?: selectableHosts.firstOrNull()?.deviceId
                ?: ""
        )
    }
    val targetHost = selectableHosts.firstOrNull { it.deviceId == selectedHostId }
    val isWindowsHost = targetHost?.isWindows ?: true
    val hostDisplayName = targetHost?.name?.ifBlank { targetHost.deviceId } ?: "未选择主机"
    val isDirectConnected = targetHost != null && status.isPeerConnected(targetHost.deviceId)

    val fileNames = remember(uris) {
        uris.map { uri ->
            val raw = queryDisplayName(context.applicationContext, uri) ?: "shared_${System.currentTimeMillis()}"
            raw.replace('/', '_').replace('\\', '_').trim().ifBlank { "shared_file" }
        }
    }

    var availableFolders by remember(selectedHostId) { mutableStateOf<List<ShortcutEntry>>(emptyList()) }
    var destFolder by remember(selectedHostId) {
        mutableStateOf(
            bindStore.loadDefaultHomeDir(selectedHostId)
                ?: bindStore.loadCustomShortcuts(selectedHostId).firstOrNull()?.path
                ?: if (isWindowsHost) "C:\\Users\\Public\\Downloads" else "/tmp"
        )
    }
    var isLoadingFolders by remember(selectedHostId) { mutableStateOf(false) }

    LaunchedEffect(selectedHostId, isDirectConnected, networkConfig.allowFileProxy, controllerUrl) {
        if (selectedHostId.isBlank()) return@LaunchedEffect
        val custom = bindStore.loadCustomShortcuts(selectedHostId)
        val home = bindStore.loadDefaultHomeDir(selectedHostId)
        val initialList = buildList {
            if (!home.isNullOrBlank()) add(ShortcutEntry("主目录", home, "home"))
            addAll(custom)
        }
        availableFolders = initialList
        if (initialList.isNotEmpty()) {
            destFolder = initialList.first().path
        }
        isLoadingFolders = true
        val fetched = withContext(Dispatchers.IO) {
            if (isDirectConnected && P2pForegroundService.isEngineActive()) {
                runCatching {
                    P2pForegroundService.withActiveHandle { h ->
                        val raw = P2pNative.nativeFsListPeer(h, selectedHostId, "")
                        if (parseNativeError(raw) != null) {
                            null
                        } else {
                            val rootPaths = P2pJsonParser.parseFileList(raw)
                                .map { it.path }
                                .filter { it.isNotBlank() }
                            val sc = discoverDirectShortcuts(h, selectedHostId, rootPaths)
                            sc + rootPaths.map { ShortcutEntry(it, it, "root") }
                        }
                    }
                }.getOrNull()
            } else if (networkConfig.allowFileProxy && controllerUrl.isNotBlank() && masterToken.isNotBlank()) {
                ControllerClient.proxyFsShortcuts(controllerUrl, masterToken, selectedHostId).getOrNull()?.let { res ->
                    res.shortcuts + res.roots.map { ShortcutEntry(it, it, "root") }
                }
            } else {
                null
            }
        }
        isLoadingFolders = false
        if (!fetched.isNullOrEmpty()) {
            val merged = (initialList + fetched).distinctBy { normalizeShortcutPathKey(it.path) }
            availableFolders = merged
            if (initialList.isEmpty()) {
                val preferred = merged.firstOrNull { it.kind.equals("downloads", ignoreCase = true) }
                    ?: merged.firstOrNull { it.kind.equals("desktop", ignoreCase = true) }
                    ?: merged.first()
                destFolder = preferred.path
            }
        }
    }

    val startSharedUploads: (Boolean) -> Unit = { useProxyFallback ->
        val host = targetHost
        val folder = destFolder.trim()
        if (host == null || folder.isEmpty()) {
            onNotify("请先选择在线主机和目标目录", true)
        } else {
            val appContext = context.applicationContext
            val pathUsesWindows = isPathWindows(folder, host.isWindows)
            val sep = if (pathUsesWindows) "\\" else "/"
            val directReady = status.isPeerConnected(host.deviceId) && P2pForegroundService.isEngineActive()
            val capturedLocalApi = status.localApiUrl?.trim().orEmpty()
            val capturedController = controllerUrl
            val capturedToken = masterToken

            uris.forEachIndexed { idx, uri ->
                val fileName = fileNames.getOrElse(idx) { "shared_${System.currentTimeMillis()}" }
                val remotePath = folder.trimEnd('/', '\\') + sep + fileName
                val totalSize = queryFileSize(appContext, uri) ?: -1L
                val recId = "share-up-${UUID.randomUUID()}"
                TransferManager.add(
                    TransferRecord(
                        id = recId,
                        hostId = host.deviceId,
                        hostName = hostDisplayName,
                        fileName = fileName,
                        direction = "up",
                        status = TransferStatus.RUNNING,
                        detail = if (directReady && !useProxyFallback) "直连分享 · $folder" else "应急代理 · $folder",
                        progressPct = 0,
                        totalBytes = totalSize.coerceAtLeast(0L)
                    )
                )
                TransferManager.launch(recId) {
                    val uploadRes = withContext(Dispatchers.IO) {
                        runCatching {
                            if (directReady && !useProxyFallback && capturedLocalApi.isNotBlank()) {
                                appContext.contentResolver.openInputStream(uri)?.use { input ->
                                    ControllerClient.localApiUploadFile(
                                        localApiUrl = capturedLocalApi,
                                        peerDeviceId = host.deviceId,
                                        remotePath = remotePath,
                                        inputStream = input,
                                        totalBytes = totalSize,
                                        token = capturedToken,
                                        shouldContinue = { !TransferManager.isStopped(recId) },
                                        onProgress = { done, total, _ -> TransferManager.reportProgress(recId, done, total) }
                                    ).getOrThrow()
                                } ?: error("无法读取分享文件")
                            } else {
                                appContext.contentResolver.openInputStream(uri)?.use { input ->
                                    ControllerClient.proxyFsUploadFile(
                                        controllerUrl = capturedController,
                                        token = capturedToken,
                                        deviceId = host.deviceId,
                                        remotePath = remotePath,
                                        inputStream = input,
                                        totalBytes = totalSize,
                                        shouldContinue = { !TransferManager.isStopped(recId) },
                                        onProgress = { done, total, _ -> TransferManager.reportProgress(recId, done, total) }
                                    ).getOrThrow()
                                } ?: error("无法读取分享文件")
                            }
                        }
                    }
                    if (uploadRes.exceptionOrNull() is TransferInterruptedException || TransferManager.isStopped(recId)) {
                        return@launch
                    }
                    uploadRes.onSuccess { sha ->
                        val note = if (sha.isNotBlank()) "SHA256 ${sha.take(10)}…" else "发送完成"
                        TransferManager.update(recId, TransferStatus.COMPLETED, note, 100, "")
                    }.onFailure { err ->
                        val msg = UserFacingMessages.transferErrorToChinese(err.message, null)
                        TransferManager.update(recId, TransferStatus.FAILED, msg, null, "")
                    }
                }
            }
            onNotify("已加入 ${uris.size} 个文件发送至「$hostDisplayName」", false)
            onEnqueued(host.deviceId)
        }
    }

    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = D1Card,
        title = {
            Text(
                text = "发送到我的设备",
                fontWeight = FontWeight.Bold,
                color = D1InkPrimary
            )
        },
        text = {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(10.dp)
            ) {
                Surface(
                    shape = RoundedCornerShape(10.dp),
                    color = D1Canvas,
                    border = BorderStroke(0.5.dp, D1Border),
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Column(
                        modifier = Modifier.padding(10.dp),
                        verticalArrangement = Arrangement.spacedBy(3.dp)
                    ) {
                        Text(
                            text = "已接收 ${uris.size} 个待发送文件",
                            fontSize = 12.sp,
                            fontWeight = FontWeight.SemiBold,
                            color = D1InkPrimary
                        )
                        val previewNames = fileNames.take(3).joinToString("、")
                        val suffix = if (fileNames.size > 3) " 等 ${fileNames.size} 项" else ""
                        Text(
                            text = "$previewNames$suffix",
                            fontSize = 11.sp,
                            color = D1InkSecondary,
                            maxLines = 2,
                            overflow = TextOverflow.Ellipsis
                        )
                    }
                }

                if (selectableHosts.isEmpty()) {
                    Text(
                        text = "当前没有可用主机，请先绑定控制中心并确认电脑在线。",
                        fontSize = 12.sp,
                        color = D1Danger
                    )
                } else {
                    Text("选择目标主机", fontSize = 12.sp, fontWeight = FontWeight.SemiBold, color = D1InkSecondary)
                    LazyRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        items(selectableHosts, key = { it.deviceId }) { host ->
                            val selected = host.deviceId == selectedHostId
                            Surface(
                                shape = RoundedCornerShape(999.dp),
                                color = if (selected) D1Cobalt else D1Canvas,
                                border = if (selected) null else BorderStroke(0.75.dp, D1Border),
                                modifier = Modifier.clickable { selectedHostId = host.deviceId }
                            ) {
                                Text(
                                    text = host.name.ifBlank { host.deviceId },
                                    fontSize = 12.sp,
                                    fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                                    color = if (selected) Color.White else D1InkPrimary,
                                    modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp)
                                )
                            }
                        }
                    }

                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp)
                    ) {
                        Text("目标文件夹", fontSize = 12.sp, fontWeight = FontWeight.SemiBold, color = D1InkSecondary)
                        if (isLoadingFolders) {
                            CircularProgressIndicator(modifier = Modifier.size(12.dp), strokeWidth = 1.6.dp, color = D1Cobalt)
                        }
                    }
                    if (availableFolders.isNotEmpty()) {
                        LazyRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                            items(availableFolders.take(8), key = { it.path }) { sc ->
                                val selected = normalizeShortcutPathKey(destFolder) == normalizeShortcutPathKey(sc.path)
                                Surface(
                                    shape = RoundedCornerShape(8.dp),
                                    color = if (selected) D1CobaltSoft else D1Canvas,
                                    border = BorderStroke(0.75.dp, if (selected) D1CobaltBorder else D1Border),
                                    modifier = Modifier.clickable { destFolder = sc.path }
                                ) {
                                    Text(
                                        text = sc.label,
                                        fontSize = 11.sp,
                                        color = if (selected) D1Cobalt else D1InkPrimary,
                                        fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 5.dp)
                                    )
                                }
                            }
                        }
                    }
                    OutlinedTextField(
                        value = destFolder,
                        onValueChange = { destFolder = it },
                        singleLine = true,
                        label = { Text("保存路径", fontSize = 11.sp) },
                        textStyle = TextStyle(fontSize = 12.sp, fontFamily = FontFamily.Monospace),
                        modifier = Modifier.fillMaxWidth()
                    )
                    if (!isDirectConnected && !networkConfig.allowFileProxy) {
                        Text(
                            text = "当前未直连，点击发送将自动开启应急文件通道上传。",
                            fontSize = 11.sp,
                            color = D1Amber
                        )
                    }
                }
            }
        },
        confirmButton = {
            Button(
                onClick = {
                    if (!isDirectConnected && !networkConfig.allowFileProxy) {
                        onEnableFileProxy { startSharedUploads(true) }
                    } else {
                        startSharedUploads(!isDirectConnected)
                    }
                },
                enabled = selectableHosts.isNotEmpty() && destFolder.isNotBlank(),
                colors = ButtonDefaults.buttonColors(containerColor = D1Cobalt),
                shape = RoundedCornerShape(10.dp)
            ) {
                Text("发送 (${uris.size})")
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text("取消", color = D1InkSecondary)
            }
        }
    )
}


@Composable
private fun TunVirtualNicBanner(
    isTunModeRequested: Boolean,
    vpnPermissionNeeded: Boolean,
    isVpnRunning: Boolean,
    tunDisplayIp: String,
    tunError: String?,
    onRequestTunPermission: () -> Unit,
    horizontalPadding: androidx.compose.ui.unit.Dp = 16.dp
) {
    when {
        isVpnRunning -> {
            Surface(
                color = D1GreenSoft,
                shape = RoundedCornerShape(14.dp),
                border = BorderStroke(0.75.dp, D1GreenBorder),
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = horizontalPadding, vertical = 4.dp)
            ) {
                Row(
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    Icon(
                        imageVector = Icons.Rounded.VpnKey,
                        contentDescription = null,
                        tint = D1Green,
                        modifier = Modifier.size(18.dp)
                    )
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = "虚拟网卡已启用 · $tunDisplayIp",
                            color = D1Green,
                            fontSize = 13.sp,
                            fontWeight = FontWeight.SemiBold,
                            style = TnumStyle
                        )
                        if (!tunError.isNullOrBlank()) {
                            Text(
                                text = tunError,
                                color = D1Amber,
                                fontSize = 11.sp,
                                maxLines = 2,
                                overflow = TextOverflow.Ellipsis
                            )
                        }
                    }
                }
            }
        }
        isTunModeRequested && vpnPermissionNeeded -> {
            Surface(
                color = D1CobaltSoft,
                shape = RoundedCornerShape(14.dp),
                border = BorderStroke(0.75.dp, D1CobaltBorder),
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = horizontalPadding, vertical = 4.dp)
                    .clickable(onClick = onRequestTunPermission)
            ) {
                Row(
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp)
                ) {
                    Icon(
                        imageVector = Icons.Rounded.VpnKey,
                        contentDescription = null,
                        tint = D1Cobalt,
                        modifier = Modifier.size(20.dp)
                    )
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = "开启虚拟网卡组网 (需授予 VPN 权限)",
                            color = D1Cobalt,
                            fontSize = 13.sp,
                            fontWeight = FontWeight.SemiBold
                        )
                        Text(
                            text = "点击一键授权并自动分配虚拟 IP：$tunDisplayIp",
                            color = D1InkSecondary,
                            fontSize = 11.sp,
                            style = TnumStyle
                        )
                    }
                    Surface(
                        shape = RoundedCornerShape(8.dp),
                        color = D1Cobalt
                    ) {
                        Text(
                            text = "一键开启",
                            color = Color.White,
                            fontSize = 11.sp,
                            fontWeight = FontWeight.SemiBold,
                            modifier = Modifier.padding(horizontal = 10.dp, vertical = 5.dp)
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun CustomPortMappingDialog(
    initialRule: PortMappingRule?,
    sourceDeviceId: String,
    targetDeviceId: String,
    onDismiss: () -> Unit,
    onSave: (PortMappingRule, (String?) -> Unit) -> Unit
) {
    var nameInput by remember(initialRule) { mutableStateOf(initialRule?.name.orEmpty()) }
    var proto by remember(initialRule) {
        mutableStateOf(
            if (initialRule?.proto.equals("udp", ignoreCase = true)) "udp" else "tcp"
        )
    }
    var listenInput by remember(initialRule) { mutableStateOf(initialRule?.listenAddr.orEmpty()) }
    var targetInput by remember(initialRule) { mutableStateOf(initialRule?.targetAddr.orEmpty()) }
    var errorText by remember(initialRule) { mutableStateOf<String?>(null) }
    var isSaving by remember(initialRule) { mutableStateOf(false) }

    AlertDialog(
        onDismissRequest = { if (!isSaving) onDismiss() },
        containerColor = D1Card,
        title = {
            Text(
                text = if (initialRule == null) "添加自定义端口映射" else "编辑端口映射",
                fontSize = 17.sp,
                fontWeight = FontWeight.Bold,
                color = D1InkPrimary
            )
        },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                OutlinedTextField(
                    value = nameInput,
                    onValueChange = { nameInput = it; errorText = null },
                    label = { Text("规则名称（可选）", fontSize = 12.sp) },
                    placeholder = { Text("默认如 TCP 8080", fontSize = 12.sp) },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth()
                )

                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    Text(
                        text = "协议",
                        fontSize = 12.sp,
                        fontWeight = FontWeight.Medium,
                        color = D1InkSecondary
                    )
                    listOf("tcp", "udp").forEach { option ->
                        val selected = proto == option
                        Surface(
                            shape = RoundedCornerShape(999.dp),
                            color = if (selected) D1Cobalt else D1SlateSoft,
                            border = BorderStroke(0.75.dp, if (selected) D1Cobalt else D1Border),
                            modifier = Modifier.clickable {
                                proto = option
                                errorText = null
                            }
                        ) {
                            Text(
                                text = option.uppercase(Locale.US),
                                color = if (selected) Color.White else D1InkSecondary,
                                fontSize = 12.sp,
                                fontWeight = FontWeight.SemiBold,
                                modifier = Modifier.padding(horizontal = 14.dp, vertical = 5.dp)
                            )
                        }
                    }
                }

                OutlinedTextField(
                    value = listenInput,
                    onValueChange = { listenInput = it; errorText = null },
                    label = { Text("本机监听端口 / 地址", fontSize = 12.sp) },
                    placeholder = { Text("如 8080 或 127.0.0.1:8080", fontSize = 12.sp) },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth()
                )

                OutlinedTextField(
                    value = targetInput,
                    onValueChange = { targetInput = it; errorText = null },
                    label = { Text("远端目标端口 / 地址", fontSize = 12.sp) },
                    placeholder = { Text("如 8080 或 127.0.0.1:8080", fontSize = 12.sp) },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth()
                )

                if (!errorText.isNullOrBlank()) {
                    Text(
                        text = errorText.orEmpty(),
                        color = D1Danger,
                        fontSize = 12.sp
                    )
                }
            }
        },
        confirmButton = {
            Button(
                enabled = !isSaving,
                colors = ButtonDefaults.buttonColors(containerColor = D1Cobalt),
                shape = RoundedCornerShape(10.dp),
                onClick = {
                    val normalizedListen = BindUriParser.normalizePortEndpointInput(listenInput)
                    if (normalizedListen == null) {
                        errorText = "本机监听端口/地址无效（示例：8080 或 127.0.0.1:8080）"
                        return@Button
                    }
                    val normalizedTarget = BindUriParser.normalizePortEndpointInput(targetInput)
                    if (normalizedTarget == null) {
                        errorText = "远端目标端口/地址无效（示例：8080 或 127.0.0.1:8080）"
                        return@Button
                    }
                    val portNum = normalizedListen.substringAfterLast(':')
                    val resolvedName = nameInput.trim().ifBlank { "${proto.uppercase(Locale.US)} $portNum" }
                    val rule = PortMappingRule(
                        id = initialRule?.id ?: "custom-${sourceDeviceId}-${proto}-${portNum}-${System.currentTimeMillis()}",
                        name = resolvedName,
                        preset = initialRule?.preset,
                        sourceDeviceId = initialRule?.sourceDeviceId?.ifBlank { sourceDeviceId } ?: sourceDeviceId,
                        targetDeviceId = targetDeviceId,
                        proto = proto,
                        listenAddr = normalizedListen,
                        targetAddr = normalizedTarget,
                        enabled = initialRule?.enabled ?: true
                    )
                    isSaving = true
                    errorText = null
                    onSave(rule) { err ->
                        isSaving = false
                        if (err != null) {
                            errorText = err
                        }
                    }
                }
            ) {
                if (isSaving) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(14.dp),
                        strokeWidth = 2.dp,
                        color = Color.White
                    )
                    Spacer(Modifier.width(6.dp))
                }
                Text("保存并生效", fontWeight = FontWeight.SemiBold)
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss, enabled = !isSaving) {
                Text("取消", color = D1InkSecondary)
            }
        }
    )
}
