package com.p2premote.app

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.camera.core.Camera
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.ImageProxy
import androidx.camera.core.Preview
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.view.PreviewView
import androidx.compose.foundation.Canvas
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
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.CameraAlt
import androidx.compose.material.icons.rounded.ContentPaste
import androidx.compose.material.icons.rounded.Edit
import androidx.compose.material.icons.rounded.FlashOff
import androidx.compose.material.icons.rounded.FlashOn
import androidx.compose.material.icons.rounded.PhotoLibrary
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.google.zxing.BarcodeFormat
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.MultiFormatReader
import com.google.zxing.NotFoundException
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.RGBLuminanceSource
import com.google.zxing.common.GlobalHistogramBinarizer
import com.google.zxing.common.HybridBinarizer
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

private val ScannerCobalt = Color(0xFF2563EB)
private val ScannerScrim = Color(0xA6111318)

/**
 * 100% offline CameraX + ZXing pure-Java QR scanner for `p2p-remote://bind?...`
 * pairing payloads. Requires zero Google Play Services.
 */
@Composable
fun QrScannerScreen(
    onBindScanned: (BindPayload) -> Unit,
    onManualInput: () -> Unit,
    onBack: () -> Unit,
    isVerifying: Boolean = false,
    externalError: String? = null,
    verifyAttemptSeq: Int = 0
) {
    val context = LocalContext.current
    val clipboard = LocalClipboardManager.current
    val lifecycleOwner = LocalLifecycleOwner.current
    val scope = rememberCoroutineScope()

    var hasCameraPermission by remember {
        mutableStateOf(
            ContextCompat.checkSelfPermission(
                context,
                Manifest.permission.CAMERA
            ) == PackageManager.PERMISSION_GRANTED
        )
    }
    var scanError by remember { mutableStateOf<String?>(null) }
    var boundCamera by remember { mutableStateOf<Camera?>(null) }
    var torchEnabled by remember { mutableStateOf(false) }
    var isDecodingGallery by remember { mutableStateOf(false) }
    val displayError = externalError ?: scanError
    val hasFlashUnit = boundCamera?.cameraInfo?.hasFlashUnit() == true

    val permissionLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.RequestPermission()
    ) { granted ->
        hasCameraPermission = granted
        if (!granted) {
            scanError = "未授予相机权限，可使用从相册识别、粘贴链接或手动输入"
        }
    }

    val galleryPickerLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.GetContent()
    ) { uri: Uri? ->
        if (uri == null || isVerifying) return@rememberLauncherForActivityResult
        scope.launch {
            isDecodingGallery = true
            scanError = null
            val decoded = withContext(Dispatchers.IO) {
                decodeQrFromGalleryUri(context, uri)
            }
            isDecodingGallery = false
            if (decoded.isNullOrBlank()) {
                scanError = "未在所选图片中识别到二维码，请换一张清晰的截图"
            } else {
                val parsed = BindUriParser.parse(decoded)
                if (parsed != null) {
                    scanError = null
                    onBindScanned(parsed)
                } else {
                    scanError = "图片中的二维码不是有效的控制台绑定链接"
                }
            }
        }
    }

    LaunchedEffect(Unit) {
        if (!hasCameraPermission) {
            permissionLauncher.launch(Manifest.permission.CAMERA)
        }
    }

    val handlePaste: () -> Unit = {
        if (!isVerifying) {
            val text = clipboard.getText()?.text.orEmpty()
            val parsed = BindUriParser.parse(text)
            if (parsed != null) {
                scanError = null
                onBindScanned(parsed)
            } else {
                scanError = "剪贴板里没有找到有效的绑定口令，请重新复制后再试"
            }
        }
    }

    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(Color(0xFF0B0E14))
    ) {
        if (hasCameraPermission) {
            CameraPreviewWithQrAnalyzer(
                lifecycleOwner = lifecycleOwner,
                isBusy = isVerifying || isDecodingGallery,
                resetKey = verifyAttemptSeq,
                torchEnabled = torchEnabled,
                onCameraBound = { cam ->
                    boundCamera = cam
                    if (cam == null) {
                        torchEnabled = false
                    }
                },
                onRawDecoded = { raw ->
                    val parsed = BindUriParser.parse(raw)
                    if (parsed != null) {
                        scanError = null
                        onBindScanned(parsed)
                        true
                    } else {
                        scanError = "二维码不是有效的控制台绑定链接"
                        false
                    }
                },
                onCameraError = { msg ->
                    scanError = msg
                }
            )
            ScannerViewfinderOverlay()
        } else {
            PermissionPlaceholder(
                onRequestPermission = { permissionLauncher.launch(Manifest.permission.CAMERA) }
            )
        }

        // Top Bar: Back + Title + Gallery QR picker + Flashlight toggle
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .statusBarsPadding()
                .padding(horizontal = 12.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically
        ) {
            Surface(
                shape = CircleShape,
                color = Color(0x66111318)
            ) {
                IconButton(onClick = onBack) {
                    Icon(
                        imageVector = Icons.AutoMirrored.Rounded.ArrowBack,
                        contentDescription = "返回",
                        tint = Color.White
                    )
                }
            }
            Spacer(Modifier.width(12.dp))
            Text(
                text = "扫码绑定",
                color = Color.White,
                fontSize = 18.sp,
                fontWeight = FontWeight.SemiBold,
                modifier = Modifier.weight(1f)
            )
            Surface(
                shape = RoundedCornerShape(999.dp),
                color = Color(0x80111318),
                modifier = Modifier.clickable(enabled = !isVerifying && !isDecodingGallery) {
                    galleryPickerLauncher.launch("image/*")
                }
            ) {
                Row(
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(5.dp)
                ) {
                    Icon(
                        imageVector = Icons.Rounded.PhotoLibrary,
                        contentDescription = "从相册识别",
                        tint = Color.White,
                        modifier = Modifier.size(18.dp)
                    )
                    Text(
                        text = if (isDecodingGallery) "识别中…" else "从相册识别",
                        color = Color.White,
                        fontSize = 12.sp,
                        fontWeight = FontWeight.Medium
                    )
                }
            }
            if (hasCameraPermission && hasFlashUnit) {
                Spacer(Modifier.width(8.dp))
                Surface(
                    shape = CircleShape,
                    color = if (torchEnabled) ScannerCobalt else Color(0x80111318)
                ) {
                    IconButton(
                        onClick = {
                            val next = !torchEnabled
                            torchEnabled = next
                            runCatching { boundCamera?.cameraControl?.enableTorch(next) }
                        }
                    ) {
                        Icon(
                            imageVector = if (torchEnabled) Icons.Rounded.FlashOn else Icons.Rounded.FlashOff,
                            contentDescription = if (torchEnabled) "关闭手电筒" else "开启手电筒",
                            tint = Color.White
                        )
                    }
                }
            }
        }

        // Hint + Error + Fallback actions
        Column(
            modifier = Modifier
                .align(Alignment.BottomCenter)
                .fillMaxWidth()
                .padding(horizontal = 24.dp, vertical = 36.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            Text(
                text = if (isVerifying) "正在校验控制台绑定…" else "将控制台「安装配对」二维码放入框内",
                color = Color.White,
                fontSize = 14.sp,
                fontWeight = FontWeight.Medium,
                textAlign = TextAlign.Center
            )

            displayError?.let { msg ->
                Surface(
                    shape = RoundedCornerShape(12.dp),
                    color = Color(0xCCDC2626)
                ) {
                    Text(
                        text = msg,
                        color = Color.White,
                        fontSize = 12.sp,
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                        textAlign = TextAlign.Center
                    )
                }
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(12.dp)
            ) {
                Button(
                    onClick = handlePaste,
                    modifier = Modifier.weight(1f),
                    shape = RoundedCornerShape(14.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = ScannerCobalt,
                        contentColor = Color.White
                    )
                ) {
                    Icon(
                        imageVector = Icons.Rounded.ContentPaste,
                        contentDescription = null,
                        modifier = Modifier.size(18.dp)
                    )
                    Spacer(Modifier.width(6.dp))
                    Text("粘贴绑定链接", fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
                }
                OutlinedButton(
                    onClick = onManualInput,
                    modifier = Modifier.weight(1f),
                    shape = RoundedCornerShape(14.dp),
                    colors = ButtonDefaults.outlinedButtonColors(
                        containerColor = Color(0x66111318),
                        contentColor = Color.White
                    )
                ) {
                    Icon(
                        imageVector = Icons.Rounded.Edit,
                        contentDescription = null,
                        modifier = Modifier.size(18.dp)
                    )
                    Spacer(Modifier.width(6.dp))
                    Text("手动输入", fontSize = 13.sp, fontWeight = FontWeight.Medium)
                }
            }
        }
    }
}

@Composable
private fun CameraPreviewWithQrAnalyzer(
    lifecycleOwner: androidx.lifecycle.LifecycleOwner,
    isBusy: Boolean,
    resetKey: Int,
    torchEnabled: Boolean,
    onCameraBound: (Camera?) -> Unit,
    onRawDecoded: (String) -> Boolean,
    onCameraError: (String) -> Unit
) {
    val context = LocalContext.current
    val previewView = remember {
        PreviewView(context).apply {
            scaleType = PreviewView.ScaleType.FILL_CENTER
        }
    }
    val analyzerExecutor = remember(lifecycleOwner) { Executors.newSingleThreadExecutor() }
    val handled = remember { AtomicBoolean(false) }
    val busyRef = rememberUpdatedState(isBusy)
    val torchRef = rememberUpdatedState(torchEnabled)
    val mainExecutor = remember { ContextCompat.getMainExecutor(context) }

    LaunchedEffect(resetKey, isBusy) {
        if (!isBusy) {
            handled.set(false)
        }
    }

    DisposableEffect(lifecycleOwner) {
        val providerFuture = ProcessCameraProvider.getInstance(context)
        var cameraProvider: ProcessCameraProvider? = null
        var boundCam: Camera? = null
        var disposed = false

        val listener = Runnable {
            runCatching {
                val provider = providerFuture.get()
                if (disposed) {
                    provider.unbindAll()
                    return@Runnable
                }
                cameraProvider = provider

                val preview = Preview.Builder().build().also {
                    it.surfaceProvider = previewView.surfaceProvider
                }

                val analysis = ImageAnalysis.Builder()
                    .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
                    .build()
                    .also { imageAnalysis ->
                        imageAnalysis.setAnalyzer(
                            analyzerExecutor,
                            QrYuvAnalyzer { text ->
                                if (handled.get() || busyRef.value) return@QrYuvAnalyzer
                                mainExecutor.execute {
                                    if (!disposed && !handled.get() && !busyRef.value && onRawDecoded(text)) {
                                        handled.set(true)
                                    }
                                }
                            }
                        )
                    }

                provider.unbindAll()
                val cam = provider.bindToLifecycle(
                    lifecycleOwner,
                    CameraSelector.DEFAULT_BACK_CAMERA,
                    preview,
                    analysis
                )
                boundCam = cam
                onCameraBound(cam)
                if (torchRef.value && cam.cameraInfo.hasFlashUnit()) {
                    runCatching { cam.cameraControl.enableTorch(true) }
                }
            }.onFailure { err ->
                if (!disposed) {
                    onCameraError("相机启动失败: ${err.message ?: "未知错误"}")
                }
            }
        }

        providerFuture.addListener(listener, mainExecutor)

        onDispose {
            disposed = true
            runCatching { boundCam?.cameraControl?.enableTorch(false) }
            onCameraBound(null)
            runCatching { cameraProvider?.unbindAll() }
            analyzerExecutor.shutdownNow()
        }
    }

    AndroidView(
        factory = { previewView },
        modifier = Modifier.fillMaxSize()
    )
}

private fun decodeQrFromGalleryUri(context: Context, uri: Uri): String? {
    val bitmap = loadDownsampledArgbBitmap(context, uri, maxDim = 1600) ?: return null
    try {
        val width = bitmap.width
        val height = bitmap.height
        if (width <= 0 || height <= 0) return null
        val pixels = IntArray(width * height)
        bitmap.getPixels(pixels, 0, width, 0, 0, width, height)
        val source = RGBLuminanceSource(width, height, pixels)
        val reader = MultiFormatReader().apply {
            setHints(
                mapOf(
                    DecodeHintType.POSSIBLE_FORMATS to listOf(BarcodeFormat.QR_CODE),
                    DecodeHintType.TRY_HARDER to true,
                    DecodeHintType.CHARACTER_SET to "UTF-8"
                )
            )
        }
        return runCatching {
            reader.decodeWithState(BinaryBitmap(HybridBinarizer(source)))?.text
        }.getOrNull()?.takeIf { it.isNotBlank() } ?: runCatching {
            reader.reset()
            reader.decodeWithState(BinaryBitmap(GlobalHistogramBinarizer(source)))?.text
        }.getOrNull()?.takeIf { it.isNotBlank() }
    } finally {
        bitmap.recycle()
    }
}

private fun loadDownsampledArgbBitmap(context: Context, uri: Uri, maxDim: Int): Bitmap? {
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    context.contentResolver.openInputStream(uri)?.use { input ->
        BitmapFactory.decodeStream(input, null, bounds)
    } ?: return null
    if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null
    var sampleSize = 1
    while ((bounds.outWidth / sampleSize) > maxDim || (bounds.outHeight / sampleSize) > maxDim) {
        sampleSize *= 2
    }
    val decodeOpts = BitmapFactory.Options().apply {
        inSampleSize = sampleSize
        inPreferredConfig = Bitmap.Config.ARGB_8888
    }
    return context.contentResolver.openInputStream(uri)?.use { input ->
        BitmapFactory.decodeStream(input, null, decodeOpts)
    }
}

@Composable
private fun ScannerViewfinderOverlay() {
    Canvas(modifier = Modifier.fillMaxSize()) {
        val frameSize = minOf(size.width * 0.68f, size.height * 0.42f, 280.dp.toPx())
        val left = (size.width - frameSize) / 2f
        val top = (size.height - frameSize) / 2f - 24.dp.toPx()
        val right = left + frameSize
        val bottom = top + frameSize
        val cornerRadius = 18.dp.toPx()

        // 4 translucent scrim rectangles around the clear center cutout
        drawRect(
            color = ScannerScrim,
            topLeft = Offset.Zero,
            size = Size(size.width, top.coerceAtLeast(0f))
        )
        drawRect(
            color = ScannerScrim,
            topLeft = Offset(0f, bottom),
            size = Size(size.width, (size.height - bottom).coerceAtLeast(0f))
        )
        drawRect(
            color = ScannerScrim,
            topLeft = Offset(0f, top),
            size = Size(left.coerceAtLeast(0f), frameSize)
        )
        drawRect(
            color = ScannerScrim,
            topLeft = Offset(right, top),
            size = Size((size.width - right).coerceAtLeast(0f), frameSize)
        )

        // Subtle crisp white inner border
        drawRoundRect(
            color = Color(0x66FFFFFF),
            topLeft = Offset(left, top),
            size = Size(frameSize, frameSize),
            cornerRadius = CornerRadius(cornerRadius, cornerRadius),
            style = Stroke(width = 1.5.dp.toPx())
        )

        // Optical Cobalt corner brackets
        val strokeWidth = 4.dp.toPx()
        val seg = 28.dp.toPx()
        // Top-left
        drawLine(ScannerCobalt, Offset(left, top + seg), Offset(left, top + cornerRadius / 2f), strokeWidth, StrokeCap.Round)
        drawLine(ScannerCobalt, Offset(left + cornerRadius / 2f, top), Offset(left + seg, top), strokeWidth, StrokeCap.Round)
        // Top-right
        drawLine(ScannerCobalt, Offset(right - seg, top), Offset(right - cornerRadius / 2f, top), strokeWidth, StrokeCap.Round)
        drawLine(ScannerCobalt, Offset(right, top + cornerRadius / 2f), Offset(right, top + seg), strokeWidth, StrokeCap.Round)
        // Bottom-left
        drawLine(ScannerCobalt, Offset(left, bottom - seg), Offset(left, bottom - cornerRadius / 2f), strokeWidth, StrokeCap.Round)
        drawLine(ScannerCobalt, Offset(left + cornerRadius / 2f, bottom), Offset(left + seg, bottom), strokeWidth, StrokeCap.Round)
        // Bottom-right
        drawLine(ScannerCobalt, Offset(right - seg, bottom), Offset(right - cornerRadius / 2f, bottom), strokeWidth, StrokeCap.Round)
        drawLine(ScannerCobalt, Offset(right, bottom - cornerRadius / 2f), Offset(right, bottom - seg), strokeWidth, StrokeCap.Round)
    }
}

@Composable
private fun PermissionPlaceholder(onRequestPermission: () -> Unit) {
    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(32.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center
    ) {
        Surface(
            shape = CircleShape,
            color = Color(0x262563EB),
            modifier = Modifier.size(64.dp)
        ) {
            Box(contentAlignment = Alignment.Center) {
                Icon(
                    imageVector = Icons.Rounded.CameraAlt,
                    contentDescription = null,
                    tint = ScannerCobalt,
                    modifier = Modifier.size(30.dp)
                )
            }
        }
        Spacer(Modifier.height(16.dp))
        Text(
            text = "需要相机权限以扫描配对二维码",
            color = Color.White,
            fontSize = 15.sp,
            fontWeight = FontWeight.SemiBold,
            textAlign = TextAlign.Center
        )
        Spacer(Modifier.height(12.dp))
        Button(
            onClick = onRequestPermission,
            shape = RoundedCornerShape(14.dp),
            colors = ButtonDefaults.buttonColors(containerColor = ScannerCobalt)
        ) {
            Text("授予相机权限")
        }
    }
}

private class QrYuvAnalyzer(
    private val onDecoded: (String) -> Unit
) : ImageAnalysis.Analyzer {

    private val reader = MultiFormatReader().apply {
        setHints(
            mapOf(
                DecodeHintType.POSSIBLE_FORMATS to listOf(BarcodeFormat.QR_CODE),
                DecodeHintType.TRY_HARDER to true,
                DecodeHintType.CHARACTER_SET to "UTF-8"
            )
        )
    }

    override fun analyze(imageProxy: ImageProxy) {
        try {
            val plane = imageProxy.planes.firstOrNull() ?: return
            val buffer = plane.buffer
            val yBytes = ByteArray(buffer.remaining())
            buffer.get(yBytes)

            val width = imageProxy.width
            val height = imageProxy.height
            val rowStride = plane.rowStride

            val dataWidth = if (rowStride >= width && yBytes.size >= rowStride * (height - 1) + width) {
                rowStride
            } else {
                width
            }

            val source = PlanarYUVLuminanceSource(
                yBytes,
                dataWidth,
                height,
                0,
                0,
                width,
                height,
                false
            )
            val bitmap = BinaryBitmap(HybridBinarizer(source))
            val result = reader.decodeWithState(bitmap)
            val text = result?.text
            if (!text.isNullOrBlank()) {
                onDecoded(text)
            }
        } catch (_: NotFoundException) {
            // Normal when no QR code is present in the frame.
        } catch (_: Exception) {
            // Ignore malformed or transient camera frames safely.
        } finally {
            reader.reset()
            imageProxy.close()
        }
    }
}
