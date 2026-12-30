package com.p2premote.app

/**
 * JNI wrapper for `libp2p_ffi.so`.
 *
 * All native handles are self-contained (`P2pHandle`); zero global mutable
 * singletons exist on the Rust side.
 */
object P2pNative {
    init {
        System.loadLibrary("p2p_ffi")
    }

    const val ERR_OK = 0
    const val ERR_NULL_POINTER = 1
    const val ERR_INVALID_UTF8 = 2
    const val ERR_INVALID_CONFIG = 3
    const val ERR_ALREADY_STARTED = 4
    const val ERR_NOT_STARTED = 5
    const val ERR_RUNTIME = 6
    const val ERR_CONNECT_FAILED = 7
    const val ERR_RPC = 8
    const val ERR_INVALID_ARGUMENT = 9

    external fun nativeVersion(): String
    external fun nativeCreate(configJson: String): Long
    external fun nativeStart(handle: Long): Int
    external fun nativeStop(handle: Long): Int
    external fun nativeDestroy(handle: Long)
    external fun nativeStatusJson(handle: Long): String
    external fun nativeFsList(handle: Long, path: String): String
    external fun nativeFsUpload(handle: Long, localPath: String, remotePath: String): String
    external fun nativeFsDownload(handle: Long, remotePath: String, localPath: String): String
    external fun nativeFsMkdir(handle: Long, path: String): Int
    external fun nativeFsRename(handle: Long, from: String, to: String): Int
    external fun nativeFsDelete(handle: Long, path: String, recursive: Boolean): Int
    external fun nativePowerAction(
        handle: Long,
        action: String,
        delaySecs: Int,
        confirmToken: String
    ): String

    external fun nativeAttachTunFd(handle: Long, fd: Int, mtu: Int): Int
    external fun nativeDetachTun(handle: Long): Int
    external fun nativeReconnect(handle: Long): Int
    external fun nativeNetworkChanged(handle: Long): Int
    external fun nativeProbePaths(handle: Long): Int

    external fun nativeFsListPeer(handle: Long, peerDeviceId: String, path: String): String
    external fun nativeFsUploadPeer(
        handle: Long,
        peerDeviceId: String,
        localPath: String,
        remotePath: String
    ): String

    external fun nativeFsDownloadPeer(
        handle: Long,
        peerDeviceId: String,
        remotePath: String,
        localPath: String
    ): String

    external fun nativeFsMkdirPeer(handle: Long, peerDeviceId: String, path: String): Int
    external fun nativeFsRenamePeer(
        handle: Long,
        peerDeviceId: String,
        from: String,
        to: String
    ): Int

    external fun nativeFsDeletePeer(
        handle: Long,
        peerDeviceId: String,
        path: String,
        recursive: Boolean
    ): Int

    external fun nativePowerActionPeer(
        handle: Long,
        peerDeviceId: String,
        action: String,
        delaySecs: Int,
        confirmToken: String
    ): String
}
