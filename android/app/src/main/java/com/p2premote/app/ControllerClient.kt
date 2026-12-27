package com.p2premote.app

import android.content.Context
import android.content.SharedPreferences
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.BufferedReader
import java.io.InputStreamReader
import java.io.OutputStreamWriter
import java.net.HttpURLConnection
import java.net.URL
import java.util.UUID

/**
 * Lightweight zero-bloat controller HTTP client using `HttpURLConnection`.
 *
 * Every call runs on [Dispatchers.IO] and sends `Authorization: Bearer <token>`.
 * Master tokens are never logged.
 */
object ControllerClient {

    private const val CONNECT_TIMEOUT_MS = 5_000
    private const val READ_TIMEOUT_MS = 8_000

    suspend fun verifyToken(controllerUrl: String, token: String): Result<Boolean> =
        withContext(Dispatchers.IO) {
            runCatching {
                val (code, body) = executeRequest(
                    method = "POST",
                    baseUrl = controllerUrl,
                    path = "/api/v1/auth/verify",
                    token = token,
                    jsonBody = "{}"
                )
                if (code == HttpURLConnection.HTTP_UNAUTHORIZED) {
                    return@runCatching false
                }
                if (code !in 200..299) {
                    error("HTTP $code")
                }
                JSONObject(body).optBoolean("ok", true)
            }
        }

    suspend fun fetchDevices(controllerUrl: String, token: String): Result<List<DeviceItem>> =
        withContext(Dispatchers.IO) {
            runCatching {
                val (code, body) = executeRequest(
                    method = "GET",
                    baseUrl = controllerUrl,
                    path = "/api/v1/devices",
                    token = token
                )
                requireSuccess(code, body)
                P2pJsonParser.parseDevices(body)
            }
        }

    suspend fun fetchLinks(controllerUrl: String, token: String): Result<List<LinkItem>> =
        withContext(Dispatchers.IO) {
            runCatching {
                val (code, body) = executeRequest(
                    method = "GET",
                    baseUrl = controllerUrl,
                    path = "/api/v1/links",
                    token = token
                )
                requireSuccess(code, body)
                P2pJsonParser.parseLinks(body)
            }
        }

    suspend fun fetchNetwork(controllerUrl: String, token: String): Result<NetworkJson> =
        withContext(Dispatchers.IO) {
            runCatching {
                val (code, body) = executeRequest(
                    method = "GET",
                    baseUrl = controllerUrl,
                    path = "/api/v1/network",
                    token = token
                )
                requireSuccess(code, body)
                NetworkJson(rawJson = body, config = P2pJsonParser.parseNetwork(body))
            }
        }

    suspend fun saveNetwork(
        controllerUrl: String,
        token: String,
        rawJson: String
    ): Result<Int> = withContext(Dispatchers.IO) {
        runCatching {
            val (code, body) = executeRequest(
                method = "PUT",
                baseUrl = controllerUrl,
                path = "/api/v1/network",
                token = token,
                jsonBody = rawJson
            )
            requireSuccess(code, body)
            JSONObject(body).optInt("pushed_to", 0)
        }
    }

    private fun requireSuccess(code: Int, body: String) {
        if (code == HttpURLConnection.HTTP_UNAUTHORIZED) {
            error("Token 无效或已过期 (HTTP 401)")
        }
        if (code !in 200..299) {
            val msg = runCatching {
                JSONObject(body).optString("message").ifBlank {
                    JSONObject(body).optString("error")
                }
            }.getOrNull().orEmpty()
            error(if (msg.isNotBlank()) "HTTP $code: $msg" else "HTTP $code")
        }
    }

    private fun executeRequest(
        method: String,
        baseUrl: String,
        path: String,
        token: String,
        jsonBody: String? = null
    ): Pair<Int, String> {
        val cleanBase = baseUrl.trim().trimEnd('/')
        val conn = (URL("$cleanBase$path").openConnection() as HttpURLConnection).apply {
            requestMethod = method
            connectTimeout = CONNECT_TIMEOUT_MS
            readTimeout = READ_TIMEOUT_MS
            useCaches = false
            setRequestProperty("Accept", "application/json")
            setRequestProperty("Authorization", "Bearer ${token.trim()}")
            if (jsonBody != null) {
                doOutput = true
                setRequestProperty("Content-Type", "application/json; charset=utf-8")
            }
        }

        return try {
            if (jsonBody != null) {
                OutputStreamWriter(conn.outputStream, Charsets.UTF_8).use { writer ->
                    writer.write(jsonBody)
                    writer.flush()
                }
            }
            val statusCode = conn.responseCode
            val stream = if (statusCode in 200..299) conn.inputStream else conn.errorStream
            val body = stream?.let { input ->
                BufferedReader(InputStreamReader(input, Charsets.UTF_8)).use { it.readText() }
            }.orEmpty()
            statusCode to body
        } finally {
            conn.disconnect()
        }
    }
}

/**
 * Private SharedPreferences persistence for controller binding & preferences.
 * `allowBackup="false"` is configured in `AndroidManifest.xml`.
 */
class BindStore(context: Context) {

    private val prefs: SharedPreferences =
        context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    var controllerUrl: String
        get() = prefs.getString(KEY_CONTROLLER_URL, "") ?: ""
        set(value) = prefs.edit().putString(KEY_CONTROLLER_URL, value.trim().trimEnd('/')).apply()

    var masterToken: String
        get() = prefs.getString(KEY_MASTER_TOKEN, "") ?: ""
        set(value) = prefs.edit().putString(KEY_MASTER_TOKEN, value.trim()).apply()

    var activeHostId: String
        get() = prefs.getString(KEY_ACTIVE_HOST_ID, "") ?: ""
        set(value) = prefs.edit().putString(KEY_ACTIVE_HOST_ID, value.trim()).apply()

    var deviceId: String
        get() {
            val existing = prefs.getString(KEY_DEVICE_ID, "") ?: ""
            if (existing.isNotBlank()) return existing
            val generated = "android-${UUID.randomUUID().toString().take(8)}"
            prefs.edit().putString(KEY_DEVICE_ID, generated).apply()
            return generated
        }
        set(value) = prefs.edit().putString(KEY_DEVICE_ID, value.trim()).apply()

    var peerAddr: String
        get() = prefs.getString(KEY_PEER_ADDR, "") ?: ""
        set(value) = prefs.edit().putString(KEY_PEER_ADDR, value.trim()).apply()

    var pskB64: String
        get() = prefs.getString(KEY_PSK_B64, "") ?: ""
        set(value) = prefs.edit().putString(KEY_PSK_B64, value.trim()).apply()

    var enableFec: Boolean
        get() = prefs.getBoolean(KEY_ENABLE_FEC, true)
        set(value) = prefs.edit().putBoolean(KEY_ENABLE_FEC, value).apply()

    var enableVpnMode: Boolean
        get() = prefs.getBoolean(KEY_ENABLE_VPN_MODE, false)
        set(value) = prefs.edit().putBoolean(KEY_ENABLE_VPN_MODE, value).apply()

    fun isBound(): Boolean = controllerUrl.isNotBlank() && masterToken.isNotBlank()

    fun saveBind(payload: BindPayload) {
        prefs.edit()
            .putString(KEY_CONTROLLER_URL, payload.controllerUrl.trim().trimEnd('/'))
            .putString(KEY_MASTER_TOKEN, payload.token.trim())
            .apply()
    }

    fun clearBind() {
        prefs.edit()
            .remove(KEY_CONTROLLER_URL)
            .remove(KEY_MASTER_TOKEN)
            .remove(KEY_ACTIVE_HOST_ID)
            .apply()
    }

    companion object {
        private const val PREFS_NAME = "p2p_remote_bind"
        private const val KEY_CONTROLLER_URL = "controller_url"
        private const val KEY_MASTER_TOKEN = "master_token"
        private const val KEY_ACTIVE_HOST_ID = "active_host_id"
        private const val KEY_DEVICE_ID = "device_id"
        private const val KEY_PEER_ADDR = "peer_addr"
        private const val KEY_PSK_B64 = "psk_b64"
        private const val KEY_ENABLE_FEC = "enable_fec"
        private const val KEY_ENABLE_VPN_MODE = "enable_vpn_mode"
    }
}
