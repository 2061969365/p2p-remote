package com.p2premote.app

import android.content.Intent
import android.graphics.Rect
import android.os.Bundle
import android.os.ParcelFileDescriptor
import android.util.Log
import android.view.accessibility.AccessibilityNodeInfo
import androidx.core.content.ContextCompat
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import kotlinx.coroutines.runBlocking
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Assume
import org.junit.Test
import org.junit.runner.RunWith
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.File
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.HttpURLConnection
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.Socket
import java.net.URL
import java.net.URLEncoder
import java.security.MessageDigest
import java.security.SecureRandom
import java.security.cert.X509Certificate
import javax.net.ssl.HostnameVerifier
import javax.net.ssl.HttpsURLConnection
import javax.net.ssl.SSLContext
import javax.net.ssl.TrustManager
import javax.net.ssl.X509TrustManager
import kotlin.random.Random

/**
 * Emulator E2E instrumented test running against host `10.0.2.2` when
 * instrumentation arguments `peer_addr` and `psk_b64` are supplied, plus
 * optional live controller signaling punch matrix validation when
 * `controller_url` and `master_token` are supplied.
 */
@RunWith(AndroidJUnit4::class)
class P2pE2eInstrumentedTest {

    @Test
    fun nativeLibraryLoadsAndLifecycleWorks() {
        val version = P2pNative.nativeVersion()
        assertTrue("nativeVersion must be non-empty", version.isNotBlank())

        val cfg = P2pConfig(
            pskB64 = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
            allowRelay = false,
            enableTun = false
        )
        val handle = P2pNative.nativeCreate(cfg.toJson())
        assertNotEquals("nativeCreate must return valid handle", 0L, handle)
        try {
            assertEquals(P2pNative.ERR_OK, P2pNative.nativeStart(handle))
            val status = P2pJsonParser.parseStatus(P2pNative.nativeStatusJson(handle))
            assertFalse(status.allowRelay)
            assertTrue(status.hasPsk)
            assertEquals(P2pNative.ERR_OK, P2pNative.nativeStop(handle))
        } finally {
            P2pNative.nativeDestroy(handle)
        }
    }

    @Test
    fun directTunnelFileAndPowerDryRunAgainstHost() {
        val args = InstrumentationRegistry.getArguments()
        val peerAddr = args.getString("peer_addr") ?: return
        val pskB64 = args.getString("psk_b64") ?: return
        val remoteDir = args.getString("remote_dir") ?: "/tmp"

        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val srcFile = File(context.cacheDir, "android_e2e_src.bin")
        val dstFile = File(context.cacheDir, "android_e2e_dst.bin")
        val payload = ByteArray(128 * 1024) { i -> ((i * 17 + 3) and 0xFF).toByte() }
        srcFile.writeBytes(payload)
        val expectedSha = sha256Hex(payload)

        val cfg = P2pConfig(
            pskB64 = pskB64,
            peerAddr = peerAddr,
            allowRelay = false,
            enableTun = false
        )
        val handle = P2pNative.nativeCreate(cfg.toJson())
        assertNotEquals(0L, handle)
        try {
            assertEquals(P2pNative.ERR_OK, P2pNative.nativeStart(handle))

            val remoteFile = "$remoteDir/android_e2e.bin"
            val up = P2pJsonParser.parseTransfer(
                P2pNative.nativeFsUpload(handle, srcFile.absolutePath, remoteFile)
            )
            assertTrue(up.ok)
            assertEquals(expectedSha, up.sha256)

            val dl = P2pJsonParser.parseTransfer(
                P2pNative.nativeFsDownload(handle, remoteFile, dstFile.absolutePath)
            )
            assertTrue(dl.ok)
            assertEquals(expectedSha, dl.sha256)
            assertEquals(expectedSha, sha256Hex(dstFile.readBytes()))

            val power = P2pJsonParser.parsePowerResult(
                P2pNative.nativePowerAction(handle, "reboot", 5, "ok")
            )
            assertTrue(power.accepted)
            assertTrue(power.dryRun)
            assertTrue(power.executedCommand.contains("shutdown"))

            assertEquals(P2pNative.ERR_OK, P2pNative.nativeStop(handle))
        } finally {
            P2pNative.nativeDestroy(handle)
            srcFile.delete()
            dstFile.delete()
        }
    }

    /**
     * Starts the real [P2pForegroundService] in direct-peer mode so the workflow can
     * background the app, force Doze, and probe the tunnel through adb.  The service is
     * intentionally left running after this test returns.
     */
    @Test
    fun startDirectServiceForBackgroundTest() {
        val args = InstrumentationRegistry.getArguments()
        Assume.assumeTrue(
            "Skipping startDirectServiceForBackgroundTest: background_service_start != true",
            args.getString("background_service_start") == "true"
        )
        val peerAddr = args.getString("peer_addr")?.trim().orEmpty()
        val pskB64 = args.getString("psk_b64")?.trim().orEmpty()
        assertTrue("peer_addr must be provided", peerAddr.isNotBlank())
        assertTrue("psk_b64 must be provided", pskB64.isNotBlank())

        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val context = instrumentation.targetContext
        val cfg = P2pConfig(
            pskB64 = pskB64,
            peerAddr = peerAddr,
            role = "initiator",
            // Rule indices 0 and 1 match the two host rules provisioned by
            // scripts/ci/android_e2e_provision.py.
            forwards = listOf(
                "tcp:47989=127.0.0.1:47989",
                "udp:47999=127.0.0.1:47999"
            ),
            allowRelay = false,
            enableTun = false,
            fsEnabled = true,
            fsAllowedRoots = listOf(context.filesDir.absolutePath)
        )
        val intent = Intent(context, P2pForegroundService::class.java).apply {
            action = P2pForegroundService.ACTION_START
            putExtra(P2pForegroundService.EXTRA_CONFIG_JSON, cfg.toJson())
        }
        ContextCompat.startForegroundService(context, intent)

        val deadline = System.currentTimeMillis() + 45_000L
        var lastState = "unknown"
        while (System.currentTimeMillis() < deadline) {
            lastState = P2pForegroundService.statusFlow.value.state
            if (P2pForegroundService.isEngineActive() && lastState == "connected") break
            Thread.sleep(500L)
        }
        assertTrue(
            "Direct P2P foreground service did not reach connected state (state=$lastState)",
            P2pForegroundService.isEngineActive() && lastState == "connected"
        )
    }

    /**
     * Runs in the app process after the workflow backgrounds the app and forces Doze.
     * A successful TCP + UDP echo proves the foreground service and its tunnel are
     * still forwarding while the UI is not in the foreground.
     */
    @Test
    fun backgroundKeepaliveProbe() {
        val args = InstrumentationRegistry.getArguments()
        Assume.assumeTrue(
            "Skipping backgroundKeepaliveProbe: background_probe != true",
            args.getString("background_probe") == "true"
        )
        val tcpPort = args.getString("probe_tcp_port")?.trim()?.toIntOrNull() ?: 47989
        val udpPort = args.getString("probe_udp_port")?.trim()?.toIntOrNull() ?: 47999

        val status = P2pForegroundService.refreshStatus()
        assertTrue(
            "P2P foreground service engine is not active while backgrounded",
            P2pForegroundService.isEngineActive()
        )
        assertTrue(
            "P2P tunnel is not connected while backgrounded (state=${status.state})",
            status.state == "connected" || status.stats?.established == true
        )
        val tcp = probeTcpEcho(tcpPort)
        assertTrue("TCP probe failed while backgrounded: $tcp", tcp.optBoolean("ok", false))
        val udp = probeUdpEcho(udpPort)
        assertTrue("UDP probe failed while backgrounded: $udp", udp.optBoolean("ok", false))
    }

    /**
     * Full background/Doze/Wi-Fi lifecycle in one instrumentation process.
     *
     * `am instrument` force-stops the target package when it exits, so every shell
     * assertion must run while this test is still alive.  Shell commands are issued
     * through UiAutomation (shell UID), not from the workflow after instrumentation.
     */
    @Test
    fun backgroundDozeKeepaliveTest() {
        val args = InstrumentationRegistry.getArguments()
        Assume.assumeTrue(
            "Skipping backgroundDozeKeepaliveTest: background_doze_e2e != true",
            args.getString("background_doze_e2e") == "true"
        )
        val peerAddr = args.getString("peer_addr")?.trim().orEmpty()
        val pskB64 = args.getString("psk_b64")?.trim().orEmpty()
        val tcpPort = args.getString("probe_tcp_port")?.trim()?.toIntOrNull() ?: 47989
        val udpPort = args.getString("probe_udp_port")?.trim()?.toIntOrNull() ?: 47999
        assertTrue("peer_addr must be provided", peerAddr.isNotBlank())
        assertTrue("psk_b64 must be provided", pskB64.isNotBlank())

        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val context = instrumentation.targetContext
        val cfg = P2pConfig(
            pskB64 = pskB64,
            peerAddr = peerAddr,
            role = "initiator",
            // Rule indices 0 and 1 match the two host rules provisioned by
            // scripts/ci/android_e2e_provision.py.
            forwards = listOf(
                "tcp:47989=127.0.0.1:47989",
                "udp:47999=127.0.0.1:47999"
            ),
            allowRelay = false,
            enableTun = false,
            fsEnabled = true,
            fsAllowedRoots = listOf(context.filesDir.absolutePath)
        )
        val intent = Intent(context, P2pForegroundService::class.java).apply {
            action = P2pForegroundService.ACTION_START
            putExtra(P2pForegroundService.EXTRA_CONFIG_JSON, cfg.toJson())
        }
        ContextCompat.startForegroundService(context, intent)

        val lastState = waitForServiceConnected()
        assertTrue(
            "Direct P2P foreground service did not reach connected state (state=$lastState)",
            P2pForegroundService.isEngineActive() && lastState == "connected"
        )

        assertForegroundService("before-home")
        val pidBefore = currentAppPid()
        assertTrue("P2P Remote process is not running after service start", pidBefore.isNotBlank())

        // 1) Switch to the launcher (as if switching to Moonlight) and hold 20s.
        runShell("am start -a android.intent.action.MAIN -c android.intent.category.HOME")
        Thread.sleep(20_000L)
        assertForegroundService("after-home-20s")
        assertEquals("P2P Remote PID changed after HOME", pidBefore, currentAppPid())

        // 2) Simulated Doze idle; the foreground service and PID must survive.
        runShell("dumpsys battery unplug")
        runShell("dumpsys deviceidle force-idle")
        Thread.sleep(5_000L)
        assertForegroundService("doze-idle")
        assertEquals("P2P Remote PID changed in Doze", pidBefore, currentAppPid())

        // 3) Real TCP + UDP loopback probe through the backgrounded encrypted tunnel.
        val tcp = probeTcpEcho(tcpPort)
        assertTrue("TCP probe failed while backgrounded/Doze: $tcp", tcp.optBoolean("ok", false))
        val udp = probeUdpEcho(udpPort)
        assertTrue("UDP probe failed while backgrounded/Doze: $udp", udp.optBoolean("ok", false))
        val status = P2pForegroundService.refreshStatus()
        assertTrue(
            "P2P foreground service engine is not active while backgrounded/Doze",
            P2pForegroundService.isEngineActive()
        )
        assertTrue(
            "P2P tunnel is not connected while backgrounded/Doze (state=${status.state})",
            status.state == "connected" || status.stats?.established == true
        )

        // 4) Restore battery and device-idle state.
        runShell("dumpsys deviceidle unforce")
        runShell("dumpsys battery reset")

        // 5) Wi-Fi drop/restore; the service must stay foreground with the same PID.
        runShell("svc wifi disable")
        Thread.sleep(2_000L)
        runShell("svc wifi enable")
        Thread.sleep(10_000L)
        assertForegroundService("after-wifi-toggle")
        assertEquals("P2P Remote PID changed after Wi-Fi toggle", pidBefore, currentAppPid())
        assertTrue(
            "P2P foreground service engine stopped after Wi-Fi toggle",
            P2pForegroundService.isEngineActive()
        )
    }

    @Test
    fun controllerSignalingPunchMatrix() {
        val args = InstrumentationRegistry.getArguments()
        val controllerUrl = args.getString("controller_url")?.trim().orEmpty()
        val masterToken = args.getString("master_token")?.trim().orEmpty()
        Assume.assumeTrue(
            "Skipping controllerSignalingPunchMatrix: controller_url and master_token not provided",
            controllerUrl.isNotBlank() && masterToken.isNotBlank()
        )

        val deviceId = args.getString("device_id")?.trim().orEmpty().ifBlank { "gh-android-emu" }
        val targetPeers = parseCsvArg(args.getString("target_peers")).filter { it != deviceId }
        val disableIpv6 = parseBoolArg(args.getString("disable_ipv6"), defaultValue = true)
        val fsPeers = parseCsvArg(args.getString("fs_peers")).filter { it != deviceId }
        val proxyPeers = parseCsvArg(args.getString("proxy_peers")).filter { it != deviceId }
        val sunshinePeer = args.getString("sunshine_peer")?.trim().orEmpty()
        val sunshinePort = args.getString("sunshine_port")?.trim()?.toIntOrNull() ?: 47989
        val tcpFwdPort = args.getString("tcp_fwd_port")?.trim()?.toIntOrNull() ?: 0
        val udpFwdPort = args.getString("udp_fwd_port")?.trim()?.toIntOrNull() ?: 0
        val safePowerPeer = args.getString("safe_power_peer")?.trim().orEmpty()
        val holdSecs = (args.getString("hold_secs")?.trim()?.toIntOrNull() ?: 20).coerceAtLeast(0)
        val punchTimeoutSecs = (args.getString("punch_timeout_secs")?.trim()?.toIntOrNull() ?: 120).coerceIn(10, 600)

        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val context = instrumentation.targetContext
        val startedMs = System.currentTimeMillis()
        val report = JSONObject()
            .put("device_id", deviceId)
            .put("disable_ipv6", disableIpv6)
            .put("allow_relay", false)
            .put("native_version", P2pNative.nativeVersion())
            .put("target_peers", JSONArray(targetPeers))

        val errors = ArrayList<String>()

        // 1. Controller Bind & Auto-Register (with retry loop against concurrent PUT races).
        val authVerified = runBlocking {
            ControllerClient.verifyToken(controllerUrl, masterToken).getOrElse { exc ->
                errors.add("auth_verify: ${sanitizeError(exc.message, controllerUrl, masterToken)}")
                false
            }
        }
        report.put("auth_verified", authVerified)
        assertTrue("Controller token verification failed", authVerified)

        val registerResult = registerMemberWithRetry(
            controllerUrl = controllerUrl,
            masterToken = masterToken,
            deviceId = deviceId,
            sunshinePeer = sunshinePeer
        )
        report.put("member_registered", registerResult.first)
        if (!registerResult.first) {
            registerResult.second?.let {
                errors.add("member_register: ${sanitizeError(it, controllerUrl, masterToken)}")
            }
        }
        assertTrue(
            "Failed to register $deviceId in controller network config",
            registerResult.first
        )

        // 2. Start Controller-Managed P2pNative Engine.
        val cfg = P2pConfig(
            pskB64 = "",
            peerAddr = "",
            signalingUrl = controllerUrl,
            deviceId = deviceId,
            masterToken = masterToken,
            allowRelay = false,
            enableTun = false,
            disableIpv6 = disableIpv6
        )
        val handle = P2pNative.nativeCreate(cfg.toJson())
        assertNotEquals("nativeCreate must return valid handle", 0L, handle)

        val connectedPeers = LinkedHashSet<String>()
        val peerRecords = LinkedHashMap<String, JSONObject>()
        val fsReport = JSONObject()
        val proxyReport = JSONObject()
        val forwardReport = JSONObject()
        val powerReport = JSONObject()

        try {
            val startCode = P2pNative.nativeStart(handle)
            assertEquals("nativeStart must return ERR_OK", P2pNative.ERR_OK, startCode)

            // 3. Wait for Multi-Target P2P Hole Punching (up to punchTimeoutSecs).
            val punchStartMs = System.currentTimeMillis()
            val punchDeadlineMs = punchStartMs + punchTimeoutSecs * 1000L
            val firstConnectedAt = HashMap<String, Long>()
            var lastStatus = P2pStatus()

            while (System.currentTimeMillis() < punchDeadlineMs) {
                lastStatus = runCatching {
                    P2pJsonParser.parseStatus(P2pNative.nativeStatusJson(handle))
                }.getOrDefault(lastStatus)

                val nowMs = System.currentTimeMillis()
                for (link in lastStatus.links) {
                    if (link.isConnected && link.peerDeviceId.isNotBlank()) {
                        connectedPeers.add(link.peerDeviceId)
                        firstConnectedAt.putIfAbsent(link.peerDeviceId, nowMs - punchStartMs)
                    }
                }
                if (targetPeers.isEmpty() && lastStatus.controllerConnected) {
                    break
                }
                if (targetPeers.isNotEmpty() && targetPeers.all { it in connectedPeers }) {
                    break
                }
                Thread.sleep(1_000L)
            }

            // Refresh latest status snapshot for final peer metrics.
            lastStatus = runCatching {
                P2pJsonParser.parseStatus(P2pNative.nativeStatusJson(handle))
            }.getOrDefault(lastStatus)
            val linkByPeer = lastStatus.links.associateBy { it.peerDeviceId }

            report.put("controller_connected", lastStatus.controllerConnected)
            report.put("allow_relay_runtime", lastStatus.allowRelay)

            val allObservedPeers = LinkedHashSet<String>().apply {
                addAll(targetPeers)
                addAll(linkByPeer.keys)
            }
            for (peer in allObservedPeers) {
                val link = linkByPeer[peer]
                val isConn = (link?.isConnected == true) || (peer in connectedPeers)
                val peerObj = JSONObject()
                    .put("connected", isConn)
                    .put("state", link?.state ?: if (isConn) "connected" else "timeout")
                    .put("path_kind", link?.pathKind ?: "none")
                    .put("rtt_ms", link?.rttMs ?: JSONObject.NULL)
                    .put("time_to_connect_ms", firstConnectedAt[peer] ?: JSONObject.NULL)
                peerRecords[peer] = peerObj
            }
            val peersJson = JSONObject()
            peerRecords.forEach { (k, v) -> peersJson.put(k, v) }
            report.put("peers", peersJson)

            // 4. TCP/UDP Port Forwarding & Sunshine Probe.
            if (sunshinePeer.isNotBlank()) {
                val sunObj = JSONObject().put("peer", sunshinePeer).put("port", sunshinePort)
                if (sunshinePeer in connectedPeers) {
                    val probe = probeSunshineServerInfo(sunshinePort)
                    sunObj.put("ok", probe.ok)
                        .put("http_status", probe.httpStatus)
                        .put("latency_ms", probe.latencyMs)
                    probe.error?.let {
                        sunObj.put("error", sanitizeError(it, controllerUrl, masterToken))
                    }
                } else {
                    sunObj.put("ok", false).put("error", "peer_not_connected")
                }
                forwardReport.put("sunshine", sunObj)
            }
            if (tcpFwdPort > 0) {
                val tcpRes = probeTcpEcho(tcpFwdPort)
                forwardReport.put("tcp_echo", tcpRes)
            }
            if (udpFwdPort > 0) {
                val udpRes = probeUdpEcho(udpFwdPort)
                forwardReport.put("udp_echo", udpRes)
            }
            report.put("port_forwarding", forwardReport)

            // 5. Direct FS Full CRUD + SHA-256.
            for (peer in fsPeers) {
                if (peer !in connectedPeers) {
                    fsReport.put(
                        peer,
                        JSONObject().put("ok", false).put("error", "peer_not_connected")
                    )
                    continue
                }
                val res = runDirectFsCrud(
                    handle = handle,
                    peer = peer,
                    cacheDir = context.cacheDir,
                    controllerUrl = controllerUrl,
                    masterToken = masterToken
                )
                fsReport.put(peer, res)
            }
            report.put("direct_fs", fsReport)

            // 6. Emergency File Proxy Fallback (independent of direct tunnel).
            for (peer in proxyPeers) {
                val res = runProxyFsCrudAndRange(
                    controllerUrl = controllerUrl,
                    masterToken = masterToken,
                    peer = peer,
                    cacheDir = context.cacheDir
                )
                proxyReport.put(peer, res)
            }
            report.put("proxy_fs", proxyReport)

            // 7. Multi-Host Power Safety.
            val guardRaw = P2pNative.nativePowerActionPeer(
                handle,
                "nonexistent-peer-guard",
                "reboot",
                60,
                "test-confirm"
            )
            val guardParsed = P2pJsonParser.parsePowerResult(guardRaw)
            val guardPassed = !guardParsed.accepted && guardParsed.errorCode != P2pNative.ERR_OK
            powerReport.put(
                "nonexistent_peer_guard",
                JSONObject()
                    .put("ok", guardPassed)
                    .put("accepted", guardParsed.accepted)
                    .put("error_code", guardParsed.errorCode)
            )
            if (!guardPassed) {
                errors.add("power_guard: nonexistent peer power action was unexpectedly accepted")
            }

            if (safePowerPeer.isNotBlank()) {
                val dryObj = JSONObject().put("peer", safePowerPeer)
                if (safePowerPeer in connectedPeers) {
                    val dryRaw = P2pNative.nativePowerActionPeer(
                        handle,
                        safePowerPeer,
                        "reboot",
                        60,
                        "matrix-dry-run"
                    )
                    val dryParsed = P2pJsonParser.parsePowerResult(dryRaw)
                    val dryOk = dryParsed.accepted && dryParsed.dryRun && dryParsed.executedCommand.isNotBlank()
                    dryObj.put("ok", dryOk)
                        .put("accepted", dryParsed.accepted)
                        .put("dry_run", dryParsed.dryRun)
                        .put("error_code", dryParsed.errorCode)
                    if (!dryOk) {
                        dryObj.put(
                            "error",
                            sanitizeError(dryParsed.error ?: dryParsed.message, controllerUrl, masterToken)
                        )
                    }
                } else {
                    dryObj.put("ok", false).put("error", "peer_not_connected")
                }
                powerReport.put("safe_power_dry_run", dryObj)
            }
            report.put("power", powerReport)

            // 8. Hold so peer jobs can observe inbound links & complete reverse checks.
            if (holdSecs > 0) {
                val holdEndMs = System.currentTimeMillis() + holdSecs * 1000L
                while (System.currentTimeMillis() < holdEndMs) {
                    Thread.sleep(1_000L)
                }
            }
        } finally {
            report.put("elapsed_ms", System.currentTimeMillis() - startedMs)
            report.put("errors", JSONArray(errors))

            val reportText = report.toString(2)
            writeMatrixReport(context, instrumentation, reportText)

            val summary = buildRedactedSummary(report)
            Log.i(TAG_MATRIX, summary)
            val statusBundle = Bundle().apply {
                putString("matrix_summary", summary)
            }
            instrumentation.sendStatus(0, statusBundle)

            runCatching { P2pNative.nativeStop(handle) }
            P2pNative.nativeDestroy(handle)
        }

        // Post-report assertions (report is already safely persisted on disk).
        val guardOk = powerReport.optJSONObject("nonexistent_peer_guard")?.optBoolean("ok", false) ?: false
        assertTrue("Multi-host power nonexistent-peer guard MUST reject", guardOk)
        assertFalse("Runtime allow_relay MUST be false", report.optBoolean("allow_relay_runtime", true))
        if (targetPeers.isNotEmpty()) {
            val missing = targetPeers.filter { it !in connectedPeers }
            assertTrue(
                "Target peers failed to punch: ${missing.joinToString(",")}",
                missing.isEmpty()
            )
        }
        for (peer in fsPeers) {
            val ok = fsReport.optJSONObject(peer)?.optBoolean("ok", false) ?: false
            assertTrue("Direct FS CRUD failed for peer $peer", ok)
        }
        for (peer in proxyPeers) {
            val ok = proxyReport.optJSONObject(peer)?.optBoolean("ok", false) ?: false
            assertTrue("Proxy FS CRUD/Range failed for peer $peer", ok)
        }
        if (sunshinePeer.isNotBlank()) {
            val ok = forwardReport.optJSONObject("sunshine")?.optBoolean("ok", false) ?: false
            assertTrue("Sunshine serverinfo probe failed for peer $sunshinePeer", ok)
        }
        if (safePowerPeer.isNotBlank()) {
            val ok = powerReport.optJSONObject("safe_power_dry_run")?.optBoolean("ok", false) ?: false
            assertTrue("Safe power dry-run failed for peer $safePowerPeer", ok)
        }
    }

    @Test
    fun moonlightLiveStreamingBridge() {
        val args = InstrumentationRegistry.getArguments()
        Assume.assumeTrue(
            "Skipping moonlightLiveStreamingBridge: moonlight_live != true",
            args.getString("moonlight_live") == "true"
        )

        val controllerUrl = args.getString("controller_url")?.trim().orEmpty()
        val masterToken = args.getString("master_token")?.trim().orEmpty()
        assertTrue("controller_url must be provided", controllerUrl.isNotBlank())
        assertTrue("master_token must be provided", masterToken.isNotBlank())

        val deviceId = args.getString("device_id")?.trim().orEmpty().ifBlank { "01-gh-android" }
        val targetPeer = args.getString("target_peer")?.trim().orEmpty().ifBlank { "02-win-home" }
        val disableIpv6 = parseBoolArg(args.getString("disable_ipv6"), defaultValue = false)
        val holdSecs = (args.getString("hold_secs")?.trim()?.toIntOrNull() ?: 150).coerceIn(10, 900)

        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val context = instrumentation.targetContext
        val startedMs = System.currentTimeMillis()

        // 1. Verify Moonlight Android (com.limelight) is detectable via <queries>.
        val moonlightDetected = context.packageManager.getLaunchIntentForPackage("com.limelight") != null
        Log.i(TAG_MOONLIGHT, "moonlight_detected=$moonlightDetected device=$deviceId target=$targetPeer disable_ipv6=$disableIpv6")
        assertTrue("Moonlight Android (com.limelight) must be installed and visible via <queries>", moonlightDetected)

        // 2. Verify controller token & register + provision all 9 Sunshine mappings with retry.
        val authVerified = runBlocking {
            ControllerClient.verifyToken(controllerUrl, masterToken).getOrDefault(false)
        }
        assertTrue("Controller token verification failed", authVerified)

        val provisionResult = provisionSunshineWithRetry(
            controllerUrl = controllerUrl,
            masterToken = masterToken,
            deviceId = deviceId,
            targetPeer = targetPeer
        )
        assertTrue(
            "Failed to register $deviceId and provision 9 Sunshine mappings -> $targetPeer: ${sanitizeError(provisionResult.second, controllerUrl, masterToken)}",
            provisionResult.first
        )

        // 3. Start controller-managed P2pNative engine (allowRelay strictly false).
        val cfg = P2pConfig(
            pskB64 = "",
            peerAddr = "",
            signalingUrl = controllerUrl,
            deviceId = deviceId,
            masterToken = masterToken,
            allowRelay = false,
            enableTun = false,
            disableIpv6 = disableIpv6
        )
        val handle = P2pNative.nativeCreate(cfg.toJson())
        assertNotEquals("nativeCreate must return valid handle", 0L, handle)

        val statsSamples = JSONArray()
        var pathKind = "none"
        var initialRttMs: Double? = null
        var serverinfoHttpCode = 0
        var finalState = "unknown"
        var finalTxBytes = 0L
        var finalRxBytes = 0L
        var finalRttMs: Double? = null
        var finalLossPct: Double? = null
        var finalUdpFecRecovered = 0L
        var doneFlagSeen = false
        var tunnelConnected = false
        var lastError: String? = null

        try {
            val startCode = P2pNative.nativeStart(handle)
            assertEquals("nativeStart must return ERR_OK", P2pNative.ERR_OK, startCode)

            // 4. Wait up to 90s for direct P2P tunnel to target_peer.
            val punchDeadlineMs = System.currentTimeMillis() + 90_000L
            var lastStatus = P2pStatus()
            while (System.currentTimeMillis() < punchDeadlineMs) {
                lastStatus = runCatching {
                    P2pJsonParser.parseStatus(P2pNative.nativeStatusJson(handle))
                }.getOrDefault(lastStatus)
                val targetLink = lastStatus.links.firstOrNull { it.peerDeviceId == targetPeer && it.isConnected }
                if (targetLink != null) {
                    tunnelConnected = true
                    pathKind = targetLink.pathKind
                    initialRttMs = targetLink.rttMs
                    finalState = targetLink.state
                    break
                }
                Thread.sleep(1_000L)
            }

            if (!tunnelConnected) {
                lastError = "tunnel_timeout_90s"
                finalState = "timeout"
            }

            // 5. Probe http://127.0.0.1:47989/serverinfo (NEVER log XML body!).
            if (tunnelConnected) {
                val probe = probeSunshineServerInfo(47989)
                serverinfoHttpCode = probe.httpStatus
                if (!probe.ok) {
                    lastError = probe.error?.let { sanitizeError(it, controllerUrl, masterToken) }
                        ?: "serverinfo_http_${probe.httpStatus}"
                }
            }

            // 6. Write /sdcard/Download/p2p-tunnel-ready.json.
            val readyObj = JSONObject()
                .put("ready", tunnelConnected)
                .put("moonlight_detected", moonlightDetected)
                .put("device_id", deviceId)
                .put("target_peer", targetPeer)
                .put("path_kind", pathKind)
                .put("rtt_ms", initialRttMs ?: JSONObject.NULL)
                .put("serverinfo_http_code", serverinfoHttpCode)
                .put("mapped_ports", 9)
                .put("allow_relay", false)
            if (lastError != null) {
                readyObj.put("error", lastError)
            }
            writeNamedDownloadFile(context, instrumentation, MOONLIGHT_READY_FILE, readyObj.toString(2))
            Log.i(
                TAG_MOONLIGHT,
                "ready=$tunnelConnected path=$pathKind rtt_ms=$initialRttMs serverinfo_http=$serverinfoHttpCode mapped_ports=9"
            )

            // 7. Hold tunnel and all 9 Sunshine port forwarders alive for hold_secs or until done flag.
            val holdStartMs = System.currentTimeMillis()
            val holdEndMs = holdStartMs + holdSecs * 1000L
            var pollCount = 0
            var lastStatsMs = 0L
            while (System.currentTimeMillis() < holdEndMs) {
                if (isDoneFlagPresent(instrumentation, MOONLIGHT_DONE_FLAG)) {
                    doneFlagSeen = true
                    break
                }
                if (isDoneFlagPresent(instrumentation, UI_DUMP_REQ_FILE)) {
                    val treeJson = dumpAccessibilityTreeJson(instrumentation)
                    writeNamedDownloadFile(context, instrumentation, UI_DUMP_JSON_FILE, treeJson)
                    removeDownloadFile(instrumentation, UI_DUMP_REQ_FILE)
                }
                val nowMs = System.currentTimeMillis()
                if (nowMs - lastStatsMs >= 2_000L) {
                    lastStatsMs = nowMs
                    val rawStatus = runCatching { P2pNative.nativeStatusJson(handle) }.getOrNull()
                    if (!rawStatus.isNullOrBlank()) {
                        val statusObj = runCatching { JSONObject(rawStatus) }.getOrNull()
                        if (statusObj != null) {
                            val statsObj = statusObj.optJSONObject("tunnel_stats")
                            val parsed = runCatching { P2pJsonParser.parseStatus(rawStatus) }.getOrNull()
                            val targetLink = parsed?.links?.firstOrNull { it.peerDeviceId == targetPeer }
                            if (targetLink != null) {
                                finalState = targetLink.state
                                if (targetLink.pathKind.isNotBlank()) pathKind = targetLink.pathKind
                                if (targetLink.rttMs != null) finalRttMs = targetLink.rttMs
                            }
                            if (statsObj != null) {
                                finalTxBytes = statsObj.optLong("tx_bytes", finalTxBytes)
                                finalRxBytes = statsObj.optLong("rx_bytes", finalRxBytes)
                                if (!statsObj.isNull("rtt_ms")) {
                                    finalRttMs = statsObj.optDouble("rtt_ms").takeIf { it.isFinite() }
                                }
                                if (!statsObj.isNull("loss_pct")) {
                                    finalLossPct = statsObj.optDouble("loss_pct").takeIf { it.isFinite() }
                                }
                                finalUdpFecRecovered = statsObj.optLong("udp_fec_recovered", finalUdpFecRecovered)
                            }
                            if (pollCount % 5 == 0) {
                                statsSamples.put(
                                    JSONObject()
                                        .put("t_s", (nowMs - holdStartMs) / 1000L)
                                        .put("state", finalState)
                                        .put("path_kind", pathKind)
                                        .put("tx_bytes", finalTxBytes)
                                        .put("rx_bytes", finalRxBytes)
                                        .put("rtt_ms", finalRttMs ?: JSONObject.NULL)
                                        .put("loss_pct", finalLossPct ?: JSONObject.NULL)
                                        .put("udp_fec_recovered", finalUdpFecRecovered)
                                )
                            }
                        }
                    }
                    pollCount++
                }
                Thread.sleep(250L)
            }
        } finally {
            val finalObj = JSONObject()
                .put("device_id", deviceId)
                .put("target_peer", targetPeer)
                .put("moonlight_detected", moonlightDetected)
                .put("tunnel_connected", tunnelConnected)
                .put("final_state", finalState)
                .put("path_kind", pathKind)
                .put("serverinfo_http_code", serverinfoHttpCode)
                .put("mapped_ports", 9)
                .put("allow_relay", false)
                .put("done_flag_seen", doneFlagSeen)
                .put("elapsed_ms", System.currentTimeMillis() - startedMs)
                .put(
                    "tunnel_stats",
                    JSONObject()
                        .put("tx_bytes", finalTxBytes)
                        .put("rx_bytes", finalRxBytes)
                        .put("rtt_ms", finalRttMs ?: JSONObject.NULL)
                        .put("loss_pct", finalLossPct ?: JSONObject.NULL)
                        .put("udp_fec_recovered", finalUdpFecRecovered)
                )
                .put("samples", statsSamples)
            if (lastError != null) {
                finalObj.put("error", lastError)
            }
            writeNamedDownloadFile(context, instrumentation, MOONLIGHT_FINAL_FILE, finalObj.toString(2))
            Log.i(
                TAG_MOONLIGHT,
                "final state=$finalState path=$pathKind tx=$finalTxBytes rx=$finalRxBytes rtt_ms=$finalRttMs fec_rec=$finalUdpFecRecovered done_flag=$doneFlagSeen"
            )
            runCatching { P2pNative.nativeStop(handle) }
            P2pNative.nativeDestroy(handle)
        }

        assertTrue("Direct P2P tunnel to $targetPeer did not connect within 90s", tunnelConnected)
    }

    private fun provisionSunshineWithRetry(
        controllerUrl: String,
        masterToken: String,
        deviceId: String,
        targetPeer: String
    ): Pair<Boolean, String?> = runBlocking {
        var lastError: String? = null
        for (attempt in 1..8) {
            val netRes = ControllerClient.fetchNetwork(controllerUrl, masterToken)
            if (netRes.isFailure) {
                lastError = netRes.exceptionOrNull()?.message
                Thread.sleep(400L + Random.nextLong(400L))
                continue
            }
            val net = netRes.getOrThrow()
            val registered = BindUriParser.ensureMemberRegistered(
                config = net.config,
                deviceId = deviceId,
                deviceName = deviceId,
                roleHint = "client"
            )
            val updated = BindUriParser.switchSunshineTarget(registered, deviceId, targetPeer)
            val putRes = ControllerClient.saveNetwork(controllerUrl, masterToken, updated.toJson())
            if (putRes.isFailure) {
                lastError = putRes.exceptionOrNull()?.message
                Thread.sleep(400L + Random.nextLong(500L))
                continue
            }
            Thread.sleep(250L)
            val verifyNet = ControllerClient.fetchNetwork(controllerUrl, masterToken).getOrNull()
            val memberPresent = verifyNet?.config?.members?.any { it.deviceId == deviceId } == true
            val sunshineCount = verifyNet?.config?.portMappings?.count { rule ->
                rule.enabled &&
                    rule.sourceDeviceId == deviceId &&
                    rule.targetDeviceId == targetPeer &&
                    (rule.preset.equals("sunshine", ignoreCase = true) || rule.id.startsWith("sunshine-", ignoreCase = true))
            } ?: 0
            if (memberPresent && sunshineCount >= 9) {
                return@runBlocking true to null
            }
            lastError = "verify_failed_attempt_${attempt}_member_${memberPresent}_sunshine_$sunshineCount"
            Thread.sleep(300L + Random.nextLong(500L))
        }
        false to lastError
    }

    private fun dumpAccessibilityTreeJson(instrumentation: android.app.Instrumentation): String {
        val arr = JSONArray()
        val root = runCatching { instrumentation.uiAutomation.rootInActiveWindow }.getOrNull() ?: return "[]"
        try {
            val rect = Rect()
            collectAccessibilityNodes(root, arr, rect, depth = 0, maxDepth = 40, maxNodes = 1500)
        } catch (_: Exception) {
            // Return whatever nodes were collected before the error.
        } finally {
            @Suppress("DEPRECATION")
            runCatching { root.recycle() }
        }
        return arr.toString()
    }

    private fun collectAccessibilityNodes(
        node: AccessibilityNodeInfo,
        out: JSONArray,
        rect: Rect,
        depth: Int,
        maxDepth: Int,
        maxNodes: Int
    ) {
        if (depth > maxDepth || out.length() >= maxNodes) return
        val visible = runCatching { node.isVisibleToUser }.getOrDefault(false)
        if (visible) {
            runCatching {
                node.getBoundsInScreen(rect)
                if (rect.right > rect.left && rect.bottom > rect.top && rect.right > 0 && rect.bottom > 0) {
                    out.put(
                        JSONObject()
                            .put("text", node.text?.toString().orEmpty())
                            .put("desc", node.contentDescription?.toString().orEmpty())
                            .put("id", node.viewIdResourceName.orEmpty())
                            .put("cls", node.className?.toString().orEmpty())
                            .put("clickable", node.isClickable)
                            .put("enabled", node.isEnabled)
                            .put("left", rect.left)
                            .put("top", rect.top)
                            .put("right", rect.right)
                            .put("bottom", rect.bottom)
                    )
                }
            }
        }
        val count = runCatching { node.childCount }.getOrDefault(0)
        for (i in 0 until count) {
            if (out.length() >= maxNodes) break
            val child = runCatching { node.getChild(i) }.getOrNull() ?: continue
            try {
                collectAccessibilityNodes(child, out, rect, depth + 1, maxDepth, maxNodes)
            } finally {
                @Suppress("DEPRECATION")
                runCatching { child.recycle() }
            }
        }
    }

    private fun removeDownloadFile(instrumentation: android.app.Instrumentation, fileName: String) {
        val deletedDirect = runCatching { File("/sdcard/Download/$fileName").delete() }.getOrDefault(false)
        if (!deletedDirect) {
            runCatching {
                val pfd = instrumentation.uiAutomation.executeShellCommand(
                    "rm -f '/sdcard/Download/$fileName'"
                )
                android.os.ParcelFileDescriptor.AutoCloseInputStream(pfd).use { input ->
                    input.readBytes()
                }
            }
        }
    }

    private fun isDoneFlagPresent(instrumentation: android.app.Instrumentation, fileName: String): Boolean {
        val flagFile = File("/sdcard/Download/$fileName")
        if (runCatching { flagFile.exists() }.getOrDefault(false)) {
            return true
        }
        val out = runCatching {
            val pfd = instrumentation.uiAutomation.executeShellCommand(
                "test -f '/sdcard/Download/$fileName' && echo YES || echo NO"
            )
            android.os.ParcelFileDescriptor.AutoCloseInputStream(pfd).use { input ->
                input.readBytes().toString(Charsets.UTF_8).trim()
            }
        }.getOrDefault("NO")
        return out == "YES"
    }

    private fun writeNamedDownloadFile(
        context: android.content.Context,
        instrumentation: android.app.Instrumentation,
        fileName: String,
        content: String
    ) {
        val appExtDir = context.getExternalFilesDir(null)
        val appExtFile = if (appExtDir != null) File(appExtDir, fileName) else null
        if (appExtFile != null) {
            runCatching {
                appExtFile.parentFile?.mkdirs()
                appExtFile.writeText(content, Charsets.UTF_8)
            }
        }

        val downloadFile = File("/sdcard/Download/$fileName")
        val directWrote = runCatching {
            downloadFile.parentFile?.mkdirs()
            downloadFile.writeText(content, Charsets.UTF_8)
            true
        }.getOrDefault(false)

        if (!directWrote && appExtFile != null && appExtFile.isFile) {
            runCatching {
                val pfd = instrumentation.uiAutomation.executeShellCommand(
                    "cp '${appExtFile.absolutePath}' '/sdcard/Download/$fileName'"
                )
                android.os.ParcelFileDescriptor.AutoCloseInputStream(pfd).use { input ->
                    input.readBytes()
                }
            }
        }
    }

    private fun registerMemberWithRetry(
        controllerUrl: String,
        masterToken: String,
        deviceId: String,
        sunshinePeer: String
    ): Pair<Boolean, String?> = runBlocking {
        var lastError: String? = null
        for (attempt in 1..8) {
            val netRes = ControllerClient.fetchNetwork(controllerUrl, masterToken)
            if (netRes.isFailure) {
                lastError = netRes.exceptionOrNull()?.message
                Thread.sleep(400L + Random.nextLong(400L))
                continue
            }
            val net = netRes.getOrThrow()
            var updated = BindUriParser.ensureMemberRegistered(
                config = net.config,
                deviceId = deviceId,
                deviceName = deviceId,
                roleHint = "client"
            )
            if (sunshinePeer.isNotBlank()) {
                updated = BindUriParser.switchSunshineTarget(updated, deviceId, sunshinePeer)
            }
            val putRes = ControllerClient.saveNetwork(controllerUrl, masterToken, updated.toJson())
            if (putRes.isFailure) {
                lastError = putRes.exceptionOrNull()?.message
                Thread.sleep(400L + Random.nextLong(500L))
                continue
            }
            Thread.sleep(250L)
            val verifyNet = ControllerClient.fetchNetwork(controllerUrl, masterToken).getOrNull()
            val present = verifyNet?.config?.members?.any { it.deviceId == deviceId } == true
            if (present) {
                return@runBlocking true to null
            }
            lastError = "member_not_present_after_put_attempt_$attempt"
            Thread.sleep(300L + Random.nextLong(500L))
        }
        false to lastError
    }

    private fun runDirectFsCrud(
        handle: Long,
        peer: String,
        cacheDir: File,
        controllerUrl: String,
        masterToken: String
    ): JSONObject {
        val out = JSONObject()
        val started = System.currentTimeMillis()
        val srcFile = File(cacheDir, "matrix_direct_src_${peer}_${started}.bin")
        val dstFile = File(cacheDir, "matrix_direct_dst_${peer}_${started}.bin")
        var createdDir: String? = null
        try {
            val rootsRaw = P2pNative.nativeFsListPeer(handle, peer, "")
            if (rootsRaw.trimStart().startsWith("{")) {
                val errObj = JSONObject(rootsRaw)
                return out.put("ok", false).put(
                    "error",
                    sanitizeError(
                        errObj.optString("error").ifBlank { "list_roots_code_${errObj.optInt("error_code", -1)}" },
                        controllerUrl,
                        masterToken
                    )
                )
            }
            val roots = P2pJsonParser.parseFileList(rootsRaw).map { it.path }.filter { it.isNotBlank() }
            if (roots.isEmpty()) {
                return out.put("ok", false).put("error", "empty_roots")
            }
            val (baseDir, sep) = pickSafeWritableBase(roots)
            val dirName = "p2p-android-e2e-${started}-${Random.nextInt(1000, 9999)}"
            val testDir = joinRemotePath(baseDir, dirName, sep)
            createdDir = testDir

            val mkdirCode = P2pNative.nativeFsMkdirPeer(handle, peer, testDir)
            if (mkdirCode != P2pNative.ERR_OK) {
                return out.put("ok", false).put("error", "mkdir_failed_code_$mkdirCode")
            }
            out.put("mkdir_ok", true)

            val payload = ByteArray(64 * 1024)
            SecureRandom().nextBytes(payload)
            val expectedSha = sha256Hex(payload)
            srcFile.writeBytes(payload)

            val remoteFile = joinRemotePath(testDir, "payload.bin", sep)
            val renamedFile = joinRemotePath(testDir, "payload-renamed.bin", sep)

            val up = P2pJsonParser.parseTransfer(
                P2pNative.nativeFsUploadPeer(handle, peer, srcFile.absolutePath, remoteFile)
            )
            val uploadOk = up.ok && up.sha256.equals(expectedSha, ignoreCase = true)
            out.put("upload_ok", uploadOk)
            if (!uploadOk) {
                return out.put("ok", false)
                    .put("error", sanitizeError(up.error ?: "upload_sha_mismatch", controllerUrl, masterToken))
            }

            val listEntries = P2pJsonParser.parseFileList(P2pNative.nativeFsListPeer(handle, peer, testDir))
            val listOk = listEntries.any { it.name == "payload.bin" }
            out.put("list_ok", listOk)
            if (!listOk) {
                return out.put("ok", false).put("error", "uploaded_file_missing_from_list")
            }

            val dl = P2pJsonParser.parseTransfer(
                P2pNative.nativeFsDownloadPeer(handle, peer, remoteFile, dstFile.absolutePath)
            )
            val localSha = if (dstFile.isFile) sha256Hex(dstFile.readBytes()) else ""
            val dlOk = dl.ok && dl.sha256.equals(expectedSha, ignoreCase = true) && localSha == expectedSha
            out.put("download_ok", dlOk)
            out.put("sha256_match", localSha == expectedSha)
            if (!dlOk) {
                return out.put("ok", false)
                    .put("error", sanitizeError(dl.error ?: "download_sha_mismatch", controllerUrl, masterToken))
            }

            val renameCode = P2pNative.nativeFsRenamePeer(handle, peer, remoteFile, renamedFile)
            val renameOk = renameCode == P2pNative.ERR_OK
            out.put("rename_ok", renameOk)
            if (!renameOk) {
                return out.put("ok", false).put("error", "rename_failed_code_$renameCode")
            }

            val delFileCode = P2pNative.nativeFsDeletePeer(handle, peer, renamedFile, false)
            val delDirCode = P2pNative.nativeFsDeletePeer(handle, peer, testDir, true)
            val delOk = delFileCode == P2pNative.ERR_OK && delDirCode == P2pNative.ERR_OK
            out.put("delete_ok", delOk)
            if (delDirCode == P2pNative.ERR_OK) {
                createdDir = null
            }

            out.put("ok", uploadOk && listOk && dlOk && renameOk && delOk)
                .put("bytes", payload.size)
                .put("elapsed_ms", System.currentTimeMillis() - started)
        } catch (exc: Exception) {
            out.put("ok", false)
                .put("error", sanitizeError(exc.message ?: exc.javaClass.simpleName, controllerUrl, masterToken))
        } finally {
            createdDir?.let { dir ->
                runCatching { P2pNative.nativeFsDeletePeer(handle, peer, dir, true) }
            }
            srcFile.delete()
            dstFile.delete()
        }
        return out
    }

    private fun runProxyFsCrudAndRange(
        controllerUrl: String,
        masterToken: String,
        peer: String,
        cacheDir: File
    ): JSONObject = runBlocking {
        val out = JSONObject()
        val started = System.currentTimeMillis()
        val dstFile = File(cacheDir, "matrix_proxy_dst_${peer}_${started}.bin")
        var createdDir: String? = null
        try {
            val roots = ControllerClient.proxyFsRoots(controllerUrl, masterToken, peer).getOrThrow()
            out.put("roots_count", roots.size)
            if (roots.isEmpty()) {
                return@runBlocking out.put("ok", false).put("error", "empty_proxy_roots")
            }

            val shortcuts = ControllerClient.proxyFsShortcuts(controllerUrl, masterToken, peer).getOrThrow()
            out.put("shortcuts_count", shortcuts.shortcuts.size)

            val (baseDir, sep) = pickSafeWritableBase(roots)
            val baseEntries = ControllerClient.proxyFsList(controllerUrl, masterToken, peer, baseDir).getOrThrow()
            out.put("list_ok", true)
            out.put("base_entries_count", baseEntries.size)

            val dirName = "p2p-android-proxy-${started}-${Random.nextInt(1000, 9999)}"
            val testDir = joinRemotePath(baseDir, dirName, sep)
            createdDir = testDir

            ControllerClient.proxyFsMkdir(controllerUrl, masterToken, peer, testDir).getOrThrow()

            val payload = ByteArray(32 * 1024)
            SecureRandom().nextBytes(payload)
            val expectedSha = sha256Hex(payload)
            val remoteFile = joinRemotePath(testDir, "proxy-payload.bin", sep)

            val upSha = ControllerClient.proxyFsUploadFile(
                controllerUrl = controllerUrl,
                token = masterToken,
                deviceId = peer,
                remotePath = remoteFile,
                inputStream = ByteArrayInputStream(payload),
                totalBytes = payload.size.toLong()
            ).getOrThrow()
            val uploadOk = upSha.isBlank() || upSha.equals(expectedSha, ignoreCase = true)
            out.put("upload_ok", uploadOk)

            val downloadedBytes = ControllerClient.proxyFsDownloadToFile(
                controllerUrl = controllerUrl,
                token = masterToken,
                deviceId = peer,
                remotePath = remoteFile,
                destFile = dstFile
            ).getOrThrow()
            val actualBytes = dstFile.readBytes()
            val dlSha = sha256Hex(actualBytes)
            val downloadOk = downloadedBytes == payload.size.toLong() && dlSha == expectedSha
            out.put("download_ok", downloadOk)
            out.put("sha256_match", dlSha == expectedSha)

            val rangeOk = verifyProxyRange206(
                controllerUrl = controllerUrl,
                masterToken = masterToken,
                peer = peer,
                remoteFile = remoteFile,
                expectedSlice = payload.copyOfRange(0, 1024)
            )
            out.put("range_206_ok", rangeOk)

            ControllerClient.proxyFsDelete(
                controllerUrl = controllerUrl,
                token = masterToken,
                deviceId = peer,
                path = testDir,
                recursive = true
            ).getOrThrow()
            createdDir = null
            out.put("delete_ok", true)

            out.put("ok", uploadOk && downloadOk && rangeOk)
                .put("bytes", payload.size)
                .put("elapsed_ms", System.currentTimeMillis() - started)
        } catch (exc: Exception) {
            out.put("ok", false)
                .put("error", sanitizeError(exc.message ?: exc.javaClass.simpleName, controllerUrl, masterToken))
        } finally {
            createdDir?.let { dir ->
                runCatching {
                    ControllerClient.proxyFsDelete(
                        controllerUrl = controllerUrl,
                        token = masterToken,
                        deviceId = peer,
                        path = dir,
                        recursive = true
                    )
                }
            }
            dstFile.delete()
        }
        out
    }

    private fun verifyProxyRange206(
        controllerUrl: String,
        masterToken: String,
        peer: String,
        remoteFile: String,
        expectedSlice: ByteArray
    ): Boolean {
        val cleanBase = controllerUrl.trim().trimEnd('/')
        val qPeer = URLEncoder.encode(peer, "UTF-8").replace("+", "%20")
        val qPath = URLEncoder.encode(remoteFile, "UTF-8").replace("+", "%20")
        val endByte = expectedSlice.size - 1
        val conn = (URL("$cleanBase/api/v1/proxy-fs/download?device=$qPeer&path=$qPath").openConnection() as HttpURLConnection).apply {
            requestMethod = "GET"
            connectTimeout = 5_000
            readTimeout = 30_000
            useCaches = false
            setRequestProperty("Authorization", "Bearer $masterToken")
            setRequestProperty("Range", "bytes=0-$endByte")
        }
        return try {
            val code = conn.responseCode
            val contentRange = conn.getHeaderField("Content-Range").orEmpty()
            if (code != HttpURLConnection.HTTP_PARTIAL) return false
            if (!contentRange.startsWith("bytes 0-$endByte/")) return false
            val buf = ByteArrayOutputStream()
            conn.inputStream.use { input ->
                val chunk = ByteArray(4096)
                while (true) {
                    val n = input.read(chunk)
                    if (n < 0) break
                    if (n > 0) buf.write(chunk, 0, n)
                }
            }
            buf.toByteArray().contentEquals(expectedSlice)
        } finally {
            conn.disconnect()
        }
    }

    private data class SunshineProbeResult(
        val ok: Boolean,
        val httpStatus: Int,
        val latencyMs: Long,
        val error: String? = null
    )

    private fun probeSunshineServerInfo(port: Int): SunshineProbeResult {
        val started = System.currentTimeMillis()
        val useHttps = port == 47984
        val sslSocketFactory = if (useHttps) {
            val trustAll = arrayOf<TrustManager>(
                object : X509TrustManager {
                    override fun checkClientTrusted(chain: Array<X509Certificate>, authType: String) {}
                    override fun checkServerTrusted(chain: Array<X509Certificate>, authType: String) {}
                    override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()
                }
            )
            SSLContext.getInstance("TLS").apply {
                init(null, trustAll, SecureRandom())
            }.socketFactory
        } else {
            null
        }
        val scheme = if (useHttps) "https" else "http"
        var lastErr: String? = null
        for (attempt in 1..5) {
            var conn: HttpURLConnection? = null
            try {
                conn = (URL("$scheme://127.0.0.1:$port/serverinfo").openConnection() as HttpURLConnection).apply {
                    if (this is HttpsURLConnection && sslSocketFactory != null) {
                        this.sslSocketFactory = sslSocketFactory
                        this.hostnameVerifier = HostnameVerifier { _, _ -> true }
                    }
                    requestMethod = "GET"
                    connectTimeout = 3_000
                    readTimeout = 5_000
                    useCaches = false
                }
                val code = conn.responseCode
                // Never log XML body — only verify HTTP status.
                return SunshineProbeResult(
                    ok = code == HttpURLConnection.HTTP_OK,
                    httpStatus = code,
                    latencyMs = System.currentTimeMillis() - started
                )
            } catch (exc: Exception) {
                lastErr = exc.message ?: exc.javaClass.simpleName
                Thread.sleep(600L)
            } finally {
                conn?.disconnect()
            }
        }
        return SunshineProbeResult(
            ok = false,
            httpStatus = 0,
            latencyMs = System.currentTimeMillis() - started,
            error = lastErr ?: "sunshine_probe_failed"
        )
    }

    private fun waitForServiceConnected(timeoutMs: Long = 45_000L): String {
        val deadline = System.currentTimeMillis() + timeoutMs
        var lastState = "unknown"
        while (System.currentTimeMillis() < deadline) {
            lastState = P2pForegroundService.statusFlow.value.state
            if (P2pForegroundService.isEngineActive() && lastState == "connected") {
                return lastState
            }
            Thread.sleep(500L)
        }
        return lastState
    }

    private fun runShell(command: String): String {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val pfd = instrumentation.uiAutomation.executeShellCommand(command)
        return ParcelFileDescriptor.AutoCloseInputStream(pfd)
            .bufferedReader(Charsets.UTF_8)
            .use { it.readText() }
    }

    private fun currentAppPid(): String =
        runShell("pidof com.p2premote.app")
            .trim()
            .split(Regex("\\s+"))
            .firstOrNull { it.isNotBlank() }
            .orEmpty()

    private fun assertForegroundService(label: String) {
        val dump = runShell("dumpsys activity services com.p2premote.app/.P2pForegroundService")
        Log.i("P2pBackgroundDoze", "FGS dump [$label]:\n$dump")
        assertTrue(
            "P2pForegroundService is not foreground ($label): $dump",
            dump.contains("isForeground=true")
        )
        // API 34 dumpsys prints the bitmask as `types=40000000` (hex, no 0x);
        // older/other builds may print `foregroundServiceType=...`.
        val fgsType = Regex("(?:foregroundServiceType|types)=(specialUse|0x[1-9a-fA-F][0-9a-fA-F]*|[1-9][0-9]*)")
        assertTrue(
            "P2pForegroundService has no non-zero foregroundServiceType ($label): $dump",
            fgsType.containsMatchIn(dump)
        )
    }

    private fun probeTcpEcho(port: Int): JSONObject {
        val out = JSONObject().put("port", port)
        val payload = ("p2p-android-tcp-echo:" + Random.nextBytes(256).joinToString("") { "%02x".format(it) })
            .toByteArray(Charsets.UTF_8)
        var lastErr: String? = null
        for (attempt in 1..5) {
            val started = System.currentTimeMillis()
            try {
                Socket().use { sock ->
                    sock.connect(InetSocketAddress("127.0.0.1", port), 3_000)
                    sock.soTimeout = 5_000
                    sock.getOutputStream().write(payload)
                    sock.getOutputStream().flush()
                    val buf = ByteArrayOutputStream()
                    val tmp = ByteArray(1024)
                    val input = sock.getInputStream()
                    while (buf.size() < payload.size) {
                        val n = input.read(tmp)
                        if (n < 0) break
                        buf.write(tmp, 0, n)
                    }
                    if (buf.toByteArray().contentEquals(payload)) {
                        return out.put("ok", true)
                            .put("bytes", payload.size)
                            .put("rtt_ms", System.currentTimeMillis() - started)
                    }
                    lastErr = "tcp_echo_mismatch"
                }
            } catch (exc: Exception) {
                lastErr = exc.message ?: exc.javaClass.simpleName
                Thread.sleep(500L)
            }
        }
        return out.put("ok", false).put("error", lastErr ?: "tcp_echo_failed")
    }

    private fun probeUdpEcho(port: Int): JSONObject {
        val out = JSONObject().put("port", port)
        val payload = ("p2p-android-udp-echo:" + Random.nextBytes(128).joinToString("") { "%02x".format(it) })
            .toByteArray(Charsets.UTF_8)
        var lastErr: String? = null
        DatagramSocket().use { sock ->
            sock.soTimeout = 2_000
            val addr = InetAddress.getByName("127.0.0.1")
            for (attempt in 1..5) {
                val started = System.currentTimeMillis()
                try {
                    sock.send(DatagramPacket(payload, payload.size, addr, port))
                    val recvBuf = ByteArray(4096)
                    val recvPkt = DatagramPacket(recvBuf, recvBuf.size)
                    sock.receive(recvPkt)
                    val got = recvBuf.copyOfRange(0, recvPkt.length)
                    if (got.contentEquals(payload)) {
                        return out.put("ok", true)
                            .put("bytes", payload.size)
                            .put("rtt_ms", System.currentTimeMillis() - started)
                    }
                    lastErr = "udp_echo_mismatch"
                } catch (exc: Exception) {
                    lastErr = exc.message ?: exc.javaClass.simpleName
                    Thread.sleep(400L)
                }
            }
        }
        return out.put("ok", false).put("error", lastErr ?: "udp_echo_failed")
    }

    private fun pickSafeWritableBase(roots: List<String>): Pair<String, String> {
        val first = roots.first().trim()
        val isWindows = (first.length >= 2 && first[0].isLetter() && first[1] == ':') || first.contains('\\')
        if (isWindows) {
            // If root is a scoped sandbox directory (e.g. C:\Users\...\Temp\...), use it directly.
            val normalized = first.trimEnd('\\', '/')
            if (normalized.length > 2) {
                return normalized to "\\"
            }
            val cRoot = roots.firstOrNull { it.trim().startsWith("C:", ignoreCase = true) }
            return if (cRoot != null) {
                "C:\\Users\\Public" to "\\"
            } else {
                "${normalized}\\" to "\\"
            }
        }
        // POSIX: if scoped sandbox directory (not "/"), use it directly; else "/tmp".
        val normalized = first.trimEnd('/')
        return if (normalized.isNotEmpty()) {
            normalized to "/"
        } else {
            "/tmp" to "/"
        }
    }

    private fun joinRemotePath(base: String, child: String, sep: String): String {
        val cleanBase = base.trimEnd('/', '\\')
        return if (cleanBase.isEmpty() && sep == "/") "/$child" else "$cleanBase$sep$child"
    }

    private fun writeMatrixReport(
        context: android.content.Context,
        instrumentation: android.app.Instrumentation,
        reportText: String
    ) {
        val appExtDir = context.getExternalFilesDir(null)
        val appExtFile = if (appExtDir != null) File(appExtDir, REPORT_FILE_NAME) else null
        if (appExtFile != null) {
            runCatching {
                appExtFile.parentFile?.mkdirs()
                appExtFile.writeText(reportText, Charsets.UTF_8)
            }
        }

        val downloadFile = File("/sdcard/Download/$REPORT_FILE_NAME")
        val directWrote = runCatching {
            downloadFile.parentFile?.mkdirs()
            downloadFile.writeText(reportText, Charsets.UTF_8)
            true
        }.getOrDefault(false)

        if (!directWrote && appExtFile != null && appExtFile.isFile) {
            runCatching {
                val pfd = instrumentation.uiAutomation.executeShellCommand(
                    "cp '${appExtFile.absolutePath}' '/sdcard/Download/$REPORT_FILE_NAME'"
                )
                android.os.ParcelFileDescriptor.AutoCloseInputStream(pfd).use { input ->
                    input.readBytes()
                }
            }
        }
    }

    private fun buildRedactedSummary(report: JSONObject): String {
        val peersObj = report.optJSONObject("peers")
        val peerParts = ArrayList<String>()
        if (peersObj != null) {
            val keys = peersObj.keys()
            while (keys.hasNext()) {
                val peer = keys.next()
                val p = peersObj.optJSONObject(peer) ?: continue
                peerParts.add(
                    "$peer:${p.optString("state")}(${p.optString("path_kind")},rtt=${p.opt("rtt_ms")},ttc=${p.opt("time_to_connect_ms")})"
                )
            }
        }
        return "device=${report.optString("device_id")} disable_ipv6=${report.optBoolean("disable_ipv6")} " +
            "ctrl=${report.optBoolean("controller_connected")} peers=[${peerParts.joinToString("; ")}]"
    }

    private fun sanitizeError(raw: String?, controllerUrl: String, masterToken: String): String {
        var text = raw.orEmpty()
        if (masterToken.isNotBlank()) text = text.replace(masterToken, "[REDACTED_TOKEN]")
        if (controllerUrl.isNotBlank()) text = text.replace(controllerUrl, "[REDACTED_URL]")
        text = text.replace(Regex("\\b(?:\\d{1,3}\\.){3}\\d{1,3}\\b"), "[REDACTED_IP]")
        return text.take(240)
    }

    private fun parseCsvArg(raw: String?): List<String> {
        if (raw.isNullOrBlank()) return emptyList()
        return raw.split(',').map { it.trim() }.filter { it.isNotEmpty() }
    }

    private fun parseBoolArg(raw: String?, defaultValue: Boolean): Boolean {
        val v = raw?.trim()?.lowercase() ?: return defaultValue
        return when (v) {
            "true", "1", "yes" -> true
            "false", "0", "no" -> false
            else -> defaultValue
        }
    }

    private fun sha256Hex(bytes: ByteArray): String {
        val digest = MessageDigest.getInstance("SHA-256").digest(bytes)
        return digest.joinToString("") { "%02x".format(it) }
    }

    companion object {
        private const val TAG_MATRIX = "P2pLiveMatrix"
        private const val TAG_MOONLIGHT = "P2pMoonlightLive"
        private const val REPORT_FILE_NAME = "android-matrix-result.json"
        private const val MOONLIGHT_READY_FILE = "p2p-tunnel-ready.json"
        private const val MOONLIGHT_FINAL_FILE = "p2p-tunnel-final.json"
        private const val MOONLIGHT_DONE_FLAG = "moonlight-done.flag"
        private const val UI_DUMP_REQ_FILE = "ui-dump.req"
        private const val UI_DUMP_JSON_FILE = "ui-dump.json"
    }
}
